//! `get_pane_info` (#2244), the socket side: the call goes to the loop with
//! this connection's project and tab, and the loop picks the tab from those
//! and what the call names. The loop's answer comes once the tabs' jars have
//! answered, or once [`crate::mcp_cmd::PANE_INFO_WAIT`] has passed.

use std::io::{self, Write};
use std::sync::mpsc::Sender;

use serde_json::Value;

use super::super::deadline::reply_budget;
use super::super::framing::{send_tool_error, send_tool_result};
use super::Caller;
use crate::mcp_cmd::{McpCommand, McpRequest, McpResponse};

pub(super) fn get_pane_info(
    w: &mut impl Write,
    id: &Value,
    args: &Value,
    cmd_tx: Option<&Sender<McpRequest>>,
    caller: &Caller,
) -> io::Result<()> {
    let Some(tx) = cmd_tx else {
        return send_tool_error(w, id, "get_pane_info needs a running spyc");
    };
    let command = McpCommand::GetPaneInfo {
        pane_id: args["pane_id"].as_str().map(String::from),
        all: args["all"].as_bool().unwrap_or(false),
    };
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    if tx.send(caller.request(command, reply_tx)).is_err() {
        return send_tool_error(w, id, "spyc is not running");
    }
    let budget = reply_budget("get_pane_info", args);
    match reply_rx.recv_timeout(budget) {
        Ok(McpResponse::Ok { message }) => send_tool_result(w, id, &message),
        Ok(McpResponse::Error { message }) => send_tool_error(w, id, &message),
        Err(_) => send_tool_error(
            w,
            id,
            &format!("spyc did not respond within {}s", budget.as_secs()),
        ),
    }
}
