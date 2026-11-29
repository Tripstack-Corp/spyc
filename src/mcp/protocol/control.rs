//! The control requests on spyc's MCP socket (the 3.0 review, E1):
//! `spyc/shutdown`, `spyc/release` and `spyc/upgrade`. Every process of the
//! user reaches that socket, a hosted agent's shell included, so each request
//! must carry the token of the session jar spyc runs in, which the loop checks
//! (`McpCommand::Authorize`) before the request is acted on; a spyc in no
//! session jar of its own takes none. Each is a request, answered: a refusal
//! with why, so the asking `spyc attach`, `spyc shutdown` or `:attach
//! project` says it (`spyc/upgrade` was once a notification, whose refusal
//! reached its sender as nothing: H7).

use std::io::{self, Write};
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde_json::{Value, json};

use super::super::framing::{send_error, send_result};
use super::{RELEASE_METHOD, RELEASE_WAIT, UPGRADE_METHOD, ask_within, tell};
use crate::mcp_cmd::{McpCommand, McpRequest};

/// How long the socket thread waits for the loop's word on a token.
const AUTHORIZE_WAIT: Duration = Duration::from_secs(5);

/// How long it waits for the loop to say whether it will upgrade: a look at
/// what spyc runs from and at its tabs, nothing started.
const UPGRADE_ANSWER_WAIT: Duration = Duration::from_secs(5);

/// Whether `method` may be acted on, carrying `params`' token; why not,
/// when it may not. The loop names its session jar, or refuses; the jar then
/// says whether the token is its own (`session::admits`), never the token
/// file, which another process of the user's may have written. A refusal by
/// the jar is told to the loop, which says it.
fn authorized(tx: &Sender<McpRequest>, method: &str, params: &Value) -> Result<(), String> {
    let token = params["token"].as_str().map(String::from);
    let ask = McpCommand::Authorize {
        method: method.into(),
        token: token.clone(),
        refused: None,
    };
    let answer = ask_within(tx, ask, AUTHORIZE_WAIT)?;
    let socket = answer["socket"]
        .as_str()
        .ok_or("spyc named no session jar")?;
    let token = token.unwrap_or_default();
    let refused = match crate::pane::jar::session::admits(
        std::path::Path::new(socket),
        token.as_bytes(),
        AUTHORIZE_WAIT,
    ) {
        Ok(true) => return Ok(()),
        Ok(false) => "its token isn't this session's".to_string(),
        Err(e) => format!("the session's jar didn't answer: {e:#}"),
    };
    let tell_loop = McpCommand::Authorize {
        method: method.into(),
        token: None,
        refused: Some(refused.clone()),
    };
    // The loop says it, and answers with what it said; refused either way.
    match ask_within(tx, tell_loop, AUTHORIZE_WAIT) {
        Err(said) => Err(said),
        Ok(_) => Err(format!("refused {method}: {refused}")),
    }
}

/// Why `spyc/release` is refused to the spyc that asks with `params`, which
/// would take this session and restore it (H6): one that doesn't read this
/// version, or doesn't say what it reads, is older than this session.
fn release_refusal(params: &Value) -> Option<String> {
    use crate::state::sessions::MANIFEST_VERSION;
    let Some(reads) = params["reads"].as_array() else {
        return Some(
            "the asking spyc can't say which sessions it reads, so it is older than this \
             session; upgrade it to at least this spyc's version, then `:attach project` again"
                .into(),
        );
    };
    if reads
        .iter()
        .any(|v| v.as_u64() == Some(u64::from(MANIFEST_VERSION)))
    {
        return None;
    }
    let reads: Vec<String> = reads.iter().map(ToString::to_string).collect();
    Some(format!(
        "the asking spyc reads sessions of version {}, not this one's {MANIFEST_VERSION}; \
         upgrade it to at least this spyc's version, then `:attach project` again",
        reads.join(", ")
    ))
}

/// Why `spyc/upgrade` is refused, from what `spyc attach`, the spyc
/// installed, says of itself in `params["installed"]`: one that doesn't read
/// this session's version (H6), or older than this spyc when its user didn't
/// agree (H4). Said in the answer, so `spyc attach` shows it at once. A
/// `spyc attach` that says nothing of itself is left to the loop.
fn upgrade_refusal(params: &Value) -> Option<String> {
    use crate::state::sessions::MANIFEST_VERSION;
    let installed = &params["installed"];
    let reads = installed["reads"].as_array()?;
    if !reads
        .iter()
        .any(|v| v.as_u64() == Some(u64::from(MANIFEST_VERSION)))
    {
        let reads: Vec<String> = reads.iter().map(ToString::to_string).collect();
        return Some(format!(
            "the spyc installed reads sessions of version {}, not this one's \
             {MANIFEST_VERSION}, so it would come up without them; install a spyc at least as \
             new as this session's, then `spyc attach` again",
            reads.join(", ")
        ));
    }
    let version = installed["version"].as_str()?;
    (crate::build_order::older_than_this(version) && params["older"] != true).then(|| {
        format!(
            "the spyc installed ({version}) is older than this session's ({}); \
             `spyc attach` moves to it only when you answer y to its question",
            crate::build_order::this_version()
        )
    })
}

/// What `params["installed"]` says of the spyc installed, as a command for
/// the loop; `None` from a `spyc attach` that says nothing of itself.
fn installed_said(params: &Value) -> Option<McpCommand> {
    let installed = &params["installed"];
    let reads = installed["reads"]
        .as_array()?
        .iter()
        .map(|v| v.as_u64().and_then(|v| u32::try_from(v).ok()))
        .collect::<Option<Vec<u32>>>()?;
    Some(McpCommand::InstalledSaid {
        version: installed["version"].as_str()?.to_owned(),
        reads,
    })
}

/// `spyc/shutdown`, `spyc/release` or `spyc/upgrade`, answered on `w`:
/// refused, with why, unless authorized; an upgrade is answered
/// `{"upgrading": true}` once the loop has checked what it needs, else why
/// not.
pub(super) fn request(
    w: &mut impl Write,
    id: &Value,
    method: &str,
    params: &Value,
    cmd_tx: Option<&Sender<McpRequest>>,
) -> io::Result<()> {
    let Some(tx) = cmd_tx else {
        return send_error(w, id.clone(), -32000, "spyc didn't answer");
    };
    if let Err(why) = authorized(tx, method, params) {
        return send_error(w, id.clone(), -32000, &why);
    }
    if method == RELEASE_METHOD
        && let Some(why) = release_refusal(params)
    {
        return send_error(w, id.clone(), -32000, &why);
    }
    if method == UPGRADE_METHOD
        && let Some(why) = upgrade_refusal(params)
    {
        return send_error(w, id.clone(), -32000, &why);
    }
    // What spyc attach says of the install reaches the loop first, so the
    // upgrade it answers "upgrading" to never runs that spyc again.
    if method == UPGRADE_METHOD
        && let Some(said) = installed_said(params)
        && let Err(why) = ask_within(tx, said, UPGRADE_ANSWER_WAIT)
    {
        return send_error(w, id.clone(), -32000, &why);
    }
    let asked = match method {
        RELEASE_METHOD => Some((McpCommand::Release, RELEASE_WAIT)),
        UPGRADE_METHOD if params["older"] == true => {
            Some((McpCommand::UpgradeToOlder, UPGRADE_ANSWER_WAIT))
        }
        UPGRADE_METHOD => Some((McpCommand::Upgrade, UPGRADE_ANSWER_WAIT)),
        _ => None,
    };
    if let Some((command, wait)) = asked {
        return match ask_within(tx, command, wait) {
            Ok(answer) => send_result(w, id, answer),
            Err(why) => send_error(w, id.clone(), -32000, &why),
        };
    }
    tell(tx, McpCommand::Shutdown);
    send_result(w, id, json!({}))
}
