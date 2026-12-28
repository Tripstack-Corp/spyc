//! What the loop answers for an agent in a tab on another host (#2182): the
//! questions its door here asks (`mcp::far`), each about the tab the door is
//! for. A tab that has closed, moved to another spyc or changed its host is
//! answered nothing, and no answer falls back to another tab or project.

use serde_json::json;

use super::App;
use crate::mcp_cmd::{FarAsk, McpCommand, McpResponse};
use crate::state::scope_registry::ScopeClaim;

/// The most paths a remote tab's claims may hold in all: each is matched
/// against every other tab's as claims are made and waited on.
const CLAIMED_MOST: usize = 64;

fn refuse(message: impl Into<String>) -> McpResponse {
    McpResponse::Error {
        message: message.into(),
    }
}

impl App {
    /// Answer `ask` for the tab `pane_id` on `host`, in whose project the
    /// loop runs this.
    pub(super) fn answer_far(&mut self, pane_id: &str, host: &str, ask: FarAsk) -> McpResponse {
        let tab = self.runtime.tab_of_pane(pane_id).filter(|(_, tab)| {
            let far = tab.info.far.as_ref();
            far.is_some_and(|far| far.host == host)
        });
        let Some((number, tab)) = tab else {
            return refuse("this agent's tab isn't open in this spyc any more");
        };
        let owner = tab.info.claim_owner.clone();
        let own = |claim: &&ScopeClaim| claim.owner == owner;
        let message = match ask {
            FarAsk::About => {
                let maps = &self.state.active_project().config.remote.maps;
                let pairs = maps.get(host).map_or(&[][..], |map| map.pairs());
                json!({
                    "pane": { "id": pane_id, "tab": number, "label": tab.info.shown_label() },
                    "map": pairs,
                })
            }
            FarAsk::Claims => {
                let own = self.state.scope_registry.iter().filter(own);
                let claims = own.map(|claim| {
                    json!({
                        "id": claim.id,
                        "paths": claim.paths,
                        "intent": claim.intent.as_str(),
                        "pr": claim.pr,
                        "note": claim.note,
                        "claimed_at_secs": claim.claimed_at_secs,
                    })
                });
                claims.collect()
            }
            FarAsk::Release { id } => {
                let mut of_it = self.state.scope_registry.iter().filter(own);
                if !of_it.any(|claim| claim.id == id) {
                    return refuse(format!("your tab has no claim with id {id}"));
                }
                self.state.scope_registry.retain(|claim| claim.id != id);
                json!({ "released": id })
            }
            FarAsk::Claim {
                paths,
                intent,
                pr,
                note,
            } => {
                let held = self.state.scope_registry.iter().filter(own);
                let held: usize = held.map(|claim| claim.paths.len()).sum();
                if held + paths.len() > CLAIMED_MOST {
                    return refuse(format!(
                        "refused: a tab on another host may claim {CLAIMED_MOST} paths in all, and \
                         yours has {held}. Release a claim, or claim a directory with a glob."
                    ));
                }
                return self.execute_mcp_command(McpCommand::RegisterScope {
                    pane_id: Some(pane_id.to_string()),
                    pane: None,
                    paths,
                    intent,
                    pr,
                    note,
                });
            }
        };
        McpResponse::Ok {
            message: message.to_string(),
        }
    }
}
