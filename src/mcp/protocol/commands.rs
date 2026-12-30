//! The commands the tab-targeting and worktree tool calls send the loop,
//! built from their arguments, and the tab such a call acts for.

use serde_json::Value;

use super::super::{arguments, deadline::scope_wait_ms};
use super::{Caller, ask};
use crate::mcp_cmd::{McpCommand, McpRequest};

/// `create_worktree`'s arguments, carrying the connection's own pane and cwd,
/// where the loop finds the agent's repo for a project outside any repo.
pub(super) fn create_worktree_command(
    args: &Value,
    caller: &Caller,
) -> Result<McpCommand, &'static str> {
    let branch = args["branch"].as_str().unwrap_or("").to_string();
    if branch.trim().is_empty() {
        return Err("missing required parameter: branch");
    }
    Ok(McpCommand::CreateWorktree {
        branch,
        base: args["base"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(String::from),
        open: args["open"].as_bool().unwrap_or(false),
        pane_id: caller.pane_id.clone(),
        cwd: caller.cwd.clone(),
    })
}

/// `report_status`'s arguments. A status hook adds the agent's `session_id`,
/// the Claude home it ran in and its event's metadata; a direct agent call
/// carries none of them.
fn report_status_command(
    args: &Value,
    caller: &Caller,
    tx: &std::sync::mpsc::Sender<McpRequest>,
) -> Result<McpCommand, String> {
    // A state this spyc doesn't know, from a later install's hook, goes on
    // as `working` (#1449).
    let Some(status) =
        crate::mcp_cmd::applied_status(args["status"].as_str().unwrap_or("")).map(String::from)
    else {
        return Err("status must be one of: working, blocked, idle, done, waiting".into());
    };
    let (pane_id, pane) = call_target("report_status", args, caller, tx)?;
    // The hook-only fields, which a connection naming its tab never carries:
    // the status hook reports over a one-shot that never initializes.
    let hook = if caller.own_tab().is_some() {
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

/// The tools whose command acts for the caller's own tab.
pub(super) const OWN_TAB: [&str; 5] = [
    "report_status",
    "register_scope",
    "wait_for_scope_clear",
    "post_to_board",
    "read_board",
];

/// The command of a tool of [`OWN_TAB`] from its arguments. `None` for any other.
pub(super) fn own_tab_command(
    tool: &str,
    args: &Value,
    caller: &Caller,
    tx: &std::sync::mpsc::Sender<McpRequest>,
) -> Option<Result<McpCommand, String>> {
    Some(match tool {
        "report_status" => report_status_command(args, caller, tx),
        "register_scope" => register_scope_command(args, caller, tx),
        "wait_for_scope_clear" => wait_for_scope_clear_command(args, caller, tx),
        "post_to_board" => post_to_board_command(args, caller),
        "read_board" => read_board_command(args, caller),
        _ => return None,
    })
}

/// `post_to_board`'s arguments. Who posts is the connection's own tab: one
/// with none is refused, and there is no argument to name another.
fn post_to_board_command(args: &Value, caller: &Caller) -> Result<McpCommand, String> {
    use crate::agent::board_posts::{Kind, body, line};
    let refuse = |why: String| format!("post_to_board: {why}. Nothing was posted.");
    let given = args.as_object().into_iter().flat_map(|args| args.keys());
    // What a client adds of its own accord: a name with `_` before it, and the
    // two labels agy has its model give its own tools' calls.
    let unknown = given.map(String::as_str).find(|name| {
        !name.starts_with('_')
            && !matches!(
                *name,
                "text" | "kind" | "body" | "answers" | "toolAction" | "toolSummary"
            )
    });
    if let Some(name) = unknown {
        return Err(refuse(format!(
            "it doesn't take `{name}`. It takes `text`, one line, `body`, `kind` and `answers`"
        )));
    }
    let text = line(args["text"].as_str().unwrap_or_default()).map_err(refuse)?;
    let kind = match args["kind"].as_str() {
        None => Kind::default(),
        Some(name) => Kind::named(name).ok_or_else(|| {
            let names = Kind::ALL.map(Kind::name).join(", ");
            refuse(format!("`kind` must be one of: {names}"))
        })?,
    };
    let body = match &args["body"] {
        Value::Null => String::new(),
        given => {
            let given = given.as_str();
            body(given.ok_or_else(|| refuse("`body` must be a string".to_owned()))?)
                .map_err(refuse)?
        }
    };
    let answers = match &args["answers"] {
        Value::Null => None,
        given => Some(given.as_u64().ok_or_else(|| {
            refuse("`answers` must be a post's number, as 38 for #38".to_owned())
        })?),
    };
    let Some(pane_id) = caller.own_tab().map(String::from) else {
        let why = "this connection has no tab in spyc, so there is no agent to name";
        return Err(refuse(why.to_owned()));
    };
    Ok(McpCommand::PostToBoard {
        pane_id,
        kind,
        text,
        body,
        answers,
    })
}

/// `read_board`'s arguments: a post's number, or the one after which to read.
/// Who reads is the connection's own tab, as for a post, and no argument names a
/// project.
fn read_board_command(args: &Value, caller: &Caller) -> Result<McpCommand, String> {
    let number = |name: &str| match &args[name] {
        Value::Null => Ok(None),
        given => given
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("read_board: `{name}` must be a post's number, as 38 for #38")),
    };
    let asked = crate::agent::board_reads::Asked {
        id: number("id")?,
        since: number("since")?,
    };
    if asked.id.is_some() && asked.since.is_some() {
        return Err("read_board: give `id` or `since`, not both".to_owned());
    }
    let pane_id = caller.own_tab().map(String::from);
    let pane_id = pane_id.ok_or(
        "read_board: this connection has no tab in spyc, so there is no project whose board it \
         could be",
    )?;
    Ok(McpCommand::ReadBoard { pane_id, asked })
}

/// `register_scope`'s arguments; its claim is the target tab's.
fn register_scope_command(
    args: &Value,
    caller: &Caller,
    tx: &std::sync::mpsc::Sender<McpRequest>,
) -> Result<McpCommand, String> {
    let paths = scope_paths("register_scope", args)?;
    let intent = args["intent"].as_str().unwrap_or("").to_string();
    if !matches!(intent.as_str(), "editing" | "merging") {
        return Err("intent must be 'editing' or 'merging'".into());
    }
    let (pane_id, pane) = call_target("register_scope", args, caller, tx)?;
    Ok(McpCommand::RegisterScope {
        pane_id,
        pane,
        paths,
        intent,
        pr: args["pr"].as_str().map(String::from),
        note: args["note"].as_str().map(String::from),
    })
}

/// `wait_for_scope_clear`'s arguments; the target tab's own claims never
/// block it.
fn wait_for_scope_clear_command(
    args: &Value,
    caller: &Caller,
    tx: &std::sync::mpsc::Sender<McpRequest>,
) -> Result<McpCommand, String> {
    let paths = scope_paths("wait_for_scope_clear", args)?;
    let (pane_id, pane) = call_target("wait_for_scope_clear", args, caller, tx)?;
    Ok(McpCommand::WaitForScopeClear {
        pane_id,
        pane,
        paths,
        timeout_ms: scope_wait_ms(args),
        call: None,
    })
}

/// The `paths` a scope `tool` needs: a list, or one alone as a string.
fn scope_paths(tool: &str, args: &Value) -> Result<Vec<String>, String> {
    let paths = arguments::paths(tool, &args["paths"])?;
    if paths.iter().all(String::is_empty) {
        return Err("missing required parameter: paths".into());
    }
    Ok(paths)
}

/// The tab a targeting call (`report_status`, the scope tools) acts for, as
/// the `pane_id` and `pane` number the loop resolves. A connection whose
/// `initialize` named a tab acts for that tab alone (#916), bound to it or not
/// (#2190): naming another, by id or by number, is refused, and naming its own
/// is served as its own. Any other connection keeps what it names, and one
/// naming nothing is refused by the loop.
fn call_target(
    tool: &str,
    args: &Value,
    caller: &Caller,
    tx: &std::sync::mpsc::Sender<McpRequest>,
) -> Result<(Option<String>, Option<usize>), String> {
    let (pane_id, pane) = named_target(args)?;
    let Some(own) = caller.own_tab() else {
        return Ok((pane_id.map(String::from), pane));
    };
    let refuse = |why: String| {
        format!("{tool} acts only for your own tab: {why}. Omit `pane_id` and `pane`.")
    };
    if let Some(named) = pane_id.filter(|p| *p != own) {
        return Err(refuse(format!("pane_id {named} is another tab")));
    }
    if let Some(n) = pane {
        match own_tab_number(tx, caller) {
            Some(tab) if tab == n => {}
            Some(tab) => return Err(refuse(format!("yours is [{tab}], not [{n}]"))),
            None => return Err(refuse(format!("spyc couldn't confirm [{n}] is yours"))),
        }
    }
    Ok((Some(own.to_string()), None))
}

/// The `pane_id` and `pane` in `args`, each absent or `null` when not given.
/// One of another kind is refused: read as none given, it would act for a tab
/// the caller didn't name.
fn named_target(args: &Value) -> Result<(Option<&str>, Option<usize>), String> {
    let pane_id = match &args["pane_id"] {
        Value::Null => None,
        given => Some(
            given
                .as_str()
                .ok_or("`pane_id` must be a string, the tab's `SPYC_PANE_ID`, or left out")?,
        ),
    };
    let pane = match &args["pane"] {
        Value::Null => None,
        given => Some(
            arguments::tab_number(given)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("`pane` must be a tab's number, a whole number such as 1, or left out")?,
        ),
    };
    Ok((pane_id, pane))
}

/// The number (`[N]`) `caller`'s own tab has now, as the loop reads it.
fn own_tab_number(tx: &std::sync::mpsc::Sender<McpRequest>, caller: &Caller) -> Option<usize> {
    let command = McpCommand::CallerContext {
        pane_id: caller.own_tab().map(String::from),
        project: caller.project?,
    };
    let about = ask(tx, command)?;
    about["pane"]["tab"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
}
