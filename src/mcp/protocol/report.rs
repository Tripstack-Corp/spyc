//! `report_status`'s arguments, as a status hook or an agent's own call
//! sends them, and the state each sets.

use serde_json::Value;

use super::{Caller, call_target};
use crate::mcp_cmd::{McpCommand, McpRequest};

/// The state a report sets: one this spyc knows, or for a status hook's
/// (`by_hook`), `working` in place of one it doesn't (H11). A hook runs the
/// spyc installed, which may be later than the one that owns the tab, and
/// discards a refusal, so a state only a later spyc knows would move the
/// tab's dot not at all; `working` is the nearest any report comes to. An
/// agent's own call is told the states instead.
fn reported_status(status: &str, by_hook: bool) -> Result<String, String> {
    let known = crate::pane::AgentActivity::reportable(status).is_some()
        || matches!(
            status,
            crate::agent::codex_recovery::QUESTION_START
                | crate::agent::codex_recovery::QUESTION_END
        );
    match (known, by_hook) {
        (true, _) => Ok(status.to_string()),
        (false, true) => {
            crate::mcp::mcp_log(&format!(
                "report-status: unknown state {status:?}, counted as working"
            ));
            Ok("working".into())
        }
        (false, false) => {
            Err("status must be one of: working, blocked, idle, done, waiting".into())
        }
    }
}

/// `report_status`'s arguments. A status hook adds the agent's `session_id`,
/// the Claude home it ran in and its event's metadata; a direct agent call
/// carries none of them.
pub(super) fn report_status_command(
    args: &Value,
    caller: &Caller,
    tx: &std::sync::mpsc::Sender<McpRequest>,
) -> Result<McpCommand, String> {
    // A hook's report comes over a one-shot that never binds, and names
    // `hook_event`, null or not, as every `--report-status` has.
    let by_hook = caller.pane_id.is_none()
        && args
            .as_object()
            .is_some_and(|a| a.contains_key("hook_event"));
    let status = reported_status(args["status"].as_str().unwrap_or(""), by_hook)?;
    let (pane_id, pane) = call_target("report_status", args, caller, tx)?;
    // The hook-only fields, which a connection bound to a tab never carries:
    // the status hook reports over a one-shot that never initializes.
    let hook = if caller.pane_id.is_some() {
        &Value::Null
    } else {
        args
    };
    Ok(McpCommand::ReportStatus {
        pane_id,
        pane,
        status,
        ttl_ms: args["ttl_ms"].as_u64(),
        note: args["note"].as_str().and_then(crate::mcp_cmd::report_note),
        session_id: hook["session_id"].as_str().map(String::from),
        claude_home: hook["claude_home"]
            .as_str()
            .and_then(|dir| crate::agent::claude_home::from_config_dir(dir.as_ref())),
        claude_credential: serde_json::from_value(hook["claude_credential"].clone()).ok(),
        hook_event: crate::agent::status_hook::StatusHookEvent::from_value(&hook["hook_event"]),
    })
}

#[cfg(test)]
mod tests {
    use super::reported_status;

    #[test]
    fn only_a_hooks_unknown_state_counts_as_working() {
        assert_eq!(reported_status("blocked", true).as_deref(), Ok("blocked"));
        assert_eq!(reported_status("blocked", false).as_deref(), Ok("blocked"));
        assert_eq!(reported_status("later", true).as_deref(), Ok("working"));
        assert!(reported_status("later", false).is_err());
        assert!(reported_status("", false).is_err());
    }
}
