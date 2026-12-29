//! The panes whose projects are leaving this spyc or have left it (`:detach
//! project`, `:detach tab`), or whose jars it let go to another (`^d`,
//! `:upgrade`, another spyc's `:attach`, #2155), as the MCP socket threads
//! see them: a move's panes are marked as it starts and unmarked when the
//! moved session's jar doesn't start (#2037), and every pane is marked as
//! spyc lets its jars go (#2155). A connection bound to one answers its next
//! message "not run" when it is a request, unrun, and closes, so its proxy
//! follows the pane's jar to the spyc that has it now and sends that request
//! there, once (#2107). One read just before the mark, and reached only once
//! the move has removed the project's context file, is answered so too, not
//! that its project has closed: every move marks its panes before it removes
//! the file (#2165). A request this spyc ran is never answered so, nor is a
//! notification. One that waits in the loop as its connection closes is: it
//! has changed nothing, and leaves the loop's list (`super::parked`). An `initialize` naming one is answered "not run" too, and
//! never bound by its cwd instead: a proxy whose jar still names this spyc
//! asks the jar again until it names the spyc that has the pane. A pane that
//! comes back (`:attach project`) is answered here again.

use std::io::{self, Write};

use serde_json::{Value, json};

use super::framing::send_message;
use super::protocol::PANE_ID_META;

/// A "not run" answer's JSON-RPC code. A proxy of one install reads it from
/// a spyc of another, so the number is fixed. It is outside the range
/// JSON-RPC reserves (-32768 to -32000), where MCP takes its own codes and
/// leaves others to each server: docs/architecture/mcp.md → "An agent's MCP follows its pane's jar".
pub(super) const NOT_RUN: i32 = -31001;

/// The key a "not run" answer's `error.data` holds `true` under: with the
/// code, what makes it spyc's.
pub(super) const NOT_RUN_MARK: &str = "spyc/notRun";

/// A "not run" answer's message.
const NOT_RUN_SAYS: &str = "not run: this pane moved to another spyc";

/// The panes whose projects are moving or moved to a session of their own
/// (`:detach project`, `:detach tab`), or whose jars went to another spyc.
/// A connection bound to one answers its next message as [`answer_not_run`]
/// does and closes.
static MOVED_PANES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Mark `panes` moved ([`MOVED_PANES`]), each once.
pub fn panes_moved(panes: impl IntoIterator<Item = String>) {
    let mut moved = MOVED_PANES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for pane in panes {
        if !moved.contains(&pane) {
            moved.push(pane);
        }
    }
}

/// Unmark `panes`, back in this spyc (`:attach project`), or kept by a move
/// whose session's jar didn't start.
pub fn panes_returned(panes: &[String]) {
    MOVED_PANES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|id| !panes.contains(id));
}

/// Answer `msg`, a moved pane's message this spyc read and won't run, "not
/// run" when it is a request (#2107). A notification, or an answer to a
/// request of this spyc's, gets nothing: no request of the agent's waits on
/// it.
pub(super) fn answer_not_run(w: &mut impl Write, msg: &str) -> io::Result<()> {
    let parsed = serde_json::from_str::<Value>(msg).ok();
    let id = parsed
        .as_ref()
        .filter(|p| p.get("method").is_some())
        .and_then(|p| p.get("id"))
        .filter(|id| !id.is_null());
    match id {
        Some(id) => send_not_run(w, id),
        None => Ok(()),
    }
}

/// Answer request `id` "not run".
pub(super) fn send_not_run(w: &mut impl Write, id: &Value) -> io::Result<()> {
    let answer = json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": NOT_RUN, "message": NOT_RUN_SAYS, "data": {NOT_RUN_MARK: true}}
    });
    send_message(w, &answer.to_string())
}

/// Whether `reply`, a spyc's, says it didn't run the request it answers
/// ([`answer_not_run`]): the code and the mark both, so another server's
/// error with the same code is never read as one.
pub(super) fn says_not_run(reply: &Value) -> bool {
    let error = &reply["error"];
    error["code"] == NOT_RUN && error["data"][NOT_RUN_MARK] == true
}

/// The pane `meta`, an `initialize`'s `_meta`, names, when it has left this
/// spyc.
pub(super) fn moved_pane_in(meta: &Value) -> Option<&str> {
    meta[PANE_ID_META].as_str().filter(|p| is_moved(p))
}

/// Whether `msg` is an `initialize` naming a pane that has left this spyc:
/// a proxy following a jar that still names this spyc as it lets the pane go.
pub(super) fn initialize_names_moved(msg: &str) -> bool {
    serde_json::from_str::<Value>(msg).is_ok_and(|p| {
        p["method"] == "initialize" && moved_pane_in(&p["params"]["_meta"]).is_some()
    })
}
/// Whether pane `id` has left this spyc.
pub(super) fn is_moved(id: &str) -> bool {
    MOVED_PANES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|p| p == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_that_moved_and_came_back_is_answered_again() {
        let id = "moved-test-pane-0123".to_string();
        assert!(!is_moved(&id));
        panes_moved([id.clone()]);
        assert!(is_moved(&id));
        panes_returned(std::slice::from_ref(&id));
        assert!(!is_moved(&id));
    }
}
