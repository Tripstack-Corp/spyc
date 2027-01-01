//! `register_scope`: a claim made, or renewed when its agent makes the same
//! one again (#2679), and an answer that names what isn't a pattern and what
//! else the agent still holds (#2818).

use crate::app::App;
use crate::mcp_cmd::McpResponse;
use crate::pane::tabs::AsGiven;
use crate::state::scope_registry::{
    ScopeClaim, ScopeIntent, conflicts, next_id, not_patterns, renewed, still_holds,
};

/// What an agent asks to claim.
pub(in crate::app) struct Asked {
    pub(in crate::app) pane_id: Option<String>,
    pub(in crate::app) pane: Option<usize>,
    pub(in crate::app) paths: Vec<String>,
    pub(in crate::app) intent: String,
    pub(in crate::app) pr: Option<String>,
    pub(in crate::app) note: Option<String>,
}

impl App {
    /// Claim what `asked` names for the tab it comes from (the same targeting
    /// as `report_status`: `pane_id`, then `pane`, then the focused tab).
    pub(super) fn mcp_register_scope(&mut self, asked: Asked) -> McpResponse {
        let Some(intent) = ScopeIntent::parse(&asked.intent) else {
            let got = &asked.intent;
            let message = format!("intent must be 'editing' or 'merging', got '{got}'");
            return McpResponse::Error { message };
        };
        if asked.paths.is_empty() {
            return McpResponse::Error {
                message: "register_scope needs at least one path".into(),
            };
        }
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return McpResponse::Error {
                message: "no pane open".into(),
            };
        };
        let ids: Vec<&str> = tabs.tabs().iter().map(|t| t.info.id.as_str()).collect();
        let at = super::resolve_report_target(
            asked.pane_id.as_deref(),
            asked.pane,
            &ids,
            tabs.active_index(),
        );
        let idx = match at {
            Ok(idx) => idx,
            Err(message) => return McpResponse::Error { message },
        };
        let info = &tabs.tabs()[idx].info;
        let owner = info.claim_owner.clone();
        let owner_label = info.label.as_given(AsGiven::ScopeClaimOwner).to_owned();
        let now = crate::sysinfo::epoch_secs();
        // Any blocking overlap is said now, so the agent can decide to
        // `wait_for_scope_clear` without a separate `list_scopes`.
        let registry = &mut self.state.scope_registry;
        let blocking = conflicts(registry, &owner, &asked.paths);
        let blocking: Vec<serde_json::Value> = blocking
            .iter()
            .map(|c| serde_json::json!({ "owner": c.owner_label, "pr": c.pr, "paths": c.paths }))
            .collect();
        let unread = not_patterns(&asked.paths);
        let again = renewed(registry, &owner, &asked.paths, &intent);
        let id = if let Some(at) = again {
            let claim = &mut registry[at];
            claim.owner_label = owner_label;
            (claim.paths, claim.pr, claim.note) = (asked.paths, asked.pr, asked.note);
            claim.claimed_at_secs = now;
            claim.id
        } else {
            let id = next_id(registry, &mut self.state.claim_ids_given);
            registry.push(ScopeClaim {
                id,
                owner: owner.clone(),
                owner_label,
                paths: asked.paths,
                intent,
                pr: asked.pr,
                note: asked.note,
                claimed_at_secs: now,
            });
            id
        };
        let mut answer = serde_json::json!({
            "claim_id": id,
            "conflicting_merges": blocking,
        });
        if again.is_some() {
            answer["renewed"] = true.into();
        }
        if !unread.is_empty() {
            answer["not_patterns"] = unread.into();
        }
        if let Some(line) = still_holds(registry, &owner, Some(id)) {
            answer["still_holds"] = line.into();
        }
        McpResponse::Ok {
            message: answer.to_string(),
        }
    }

    /// The line of what the agent in the tab `owner` keys still holds, said
    /// after a `report_status done` (#2818).
    pub(super) fn held_after_done(&self, owner: &str) -> Option<String> {
        still_holds(&self.state.scope_registry, owner, None)
    }
}
