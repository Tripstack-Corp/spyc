//! A session a later spyc saved, as this build reads it (#1438): a value it
//! doesn't know degrades, and the session still loads, since `spyc -r` and a
//! jarred spyc's own restore skip a file that fails to parse.

use serde_json::{Value, json};

use super::{Manifest, SavedTab, load_manifests_in};
use crate::config::AgentHudMode;
use crate::state::scope_registry::{ScopeClaim, ScopeIntent};

/// A value no spyc has written.
const LATER: &str = "a-later-value";

/// A session of one project holding a claude tab, with a HUD choice and a
/// merge claim, as JSON.
fn saved() -> Value {
    let tab: SavedTab = serde_json::from_value(json!({
        "command": "claude", "label": "claude", "cwd": "/w",
        "agent_kind": "claude", "agent_hint": "claude"
    }))
    .expect("a tab");
    let mut m = Manifest::one_project(1_700_000_000_000, 100, "CUMIN_TEST", "/w", vec![tab]);
    m.projects[0].agent_hud = Some(AgentHudMode::Full);
    m.scope_claims.push(ScopeClaim {
        id: 1,
        owner: "owner-1".into(),
        owner_label: "claude".into(),
        paths: vec!["src/*.rs".into()],
        intent: ScopeIntent::Merging,
        pr: None,
        note: None,
        claimed_at_secs: 100,
    });
    serde_json::to_value(&m).expect("a manifest serializes")
}

/// The sessions `spyc -r` finds in a directory holding `file` alone.
fn loaded(file: &Value) -> Vec<Manifest> {
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("1700000000000.json"), file.to_string()).expect("written");
    load_manifests_in(dir.path())
}

/// The one session `file` holds, once the same file with the value this
/// build knows is seen to load.
fn the_session(file: &Value, what: &str) -> Manifest {
    assert_eq!(loaded(&saved()).len(), 1, "premise: the session loads");
    let mut found = loaded(file);
    assert_eq!(found.len(), 1, "the session was lost to {what}");
    found.remove(0)
}

/// A HUD mode this build doesn't know reads as none, which leaves the config
/// file's preference, and the session loads.
#[test]
fn an_unknown_hud_mode_reads_as_none_and_the_session_loads() {
    let mut file = saved();
    file["projects"][0]["agent_hud"] = json!(LATER);
    let session = the_session(&file, "an unknown HUD mode");
    assert_eq!(session.projects[0].agent_hud, None);
}

/// The same in a version 1 session, whose one project is flat.
#[test]
fn an_unknown_hud_mode_in_a_version_1_session_reads_as_none() {
    let v1 = json!({
        "id": 1, "saved_at": "", "epoch_secs": 100, "cwd": "/w", "tabs": [],
        "active_tab": 0, "pane_height_pct": 30, "pane_focused": false,
        "agent_hud": "full"
    });
    assert_eq!(
        loaded(&v1).first().map(|m| m.projects[0].agent_hud),
        Some(Some(AgentHudMode::Full)),
        "premise: a version 1 session with a known mode loads"
    );
    let mut file = v1;
    file["agent_hud"] = json!(LATER);
    let found = loaded(&file);
    assert_eq!(found.len(), 1, "the session was lost to an unknown HUD mode");
    assert_eq!(found[0].projects[0].agent_hud, None);
}

/// A scope intent this build doesn't know works as `editing`, which blocks
/// no one, shows as `unknown`, and the session loads with the claim.
#[test]
fn an_unknown_scope_intent_reads_as_editing_and_the_session_loads() {
    let mut file = saved();
    file["scope_claims"][0]["intent"] = json!(LATER);
    let session = the_session(&file, "an unknown scope intent");
    assert_eq!(session.scope_claims.len(), 1, "the claim was dropped");
    assert_eq!(session.scope_claims[0].intent.as_str(), "unknown");
}

/// A scope intent this build doesn't know is saved again as it was read, so
/// the later spyc that wrote it gets its own value back.
#[test]
fn an_unknown_scope_intent_is_saved_again_as_read() {
    let mut file = saved();
    file["scope_claims"][0]["intent"] = json!(LATER);
    let session = the_session(&file, "an unknown scope intent");
    let written = serde_json::to_value(&session).expect("a manifest serializes");
    assert_eq!(written["scope_claims"][0]["intent"], json!(LATER));
}
