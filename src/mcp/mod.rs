//! Minimal MCP (Model Context Protocol) server.
//!
//! Two transports:
//!   - **stdio** (`spyc --mcp`): Spawned by Claude Code. Reads
//!     JSON-RPC from stdin, proxies to the running spyc instance
//!     via a Unix domain socket, and writes responses to stdout.
//!   - **Unix socket** (`start_socket_server`): Spawns a background
//!     thread listening on `~/.local/state/spyc/mcp-<PID>.sock`.
//!     The stdio process connects here; writable actions go through
//!     the command channel to the main event loop.
//!
//! Multiple spyc instances coexist via PID-scoped sockets. The
//! `.mcp.json` carries `SPYC_MCP_SOCK` in its `env` block so the
//! stdio proxy connects to the right instance.
//!
//! Both transports share the same JSON-RPC dispatch logic.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use crate::context;

const SERVER_NAME: &str = "spyc";
// Version + short git SHA (e.g. `x.y.z (25abd0a)`) so the `initialize`
// handshake announces the exact build — an MCP client can tell whether the
// running server predates a tool it expects.
const SERVER_VERSION: &str = crate::VERSION;
const PROTOCOL_VERSION: &str = "2024-11-05";

/// The MCP handshake's shared bootstrap. Clients may attach it to each tool,
/// so keep it within the response's tested byte budget. Tool descriptions and
/// the spyc skill carry argument details and complete workflows.
pub const SERVER_INSTRUCTIONS: &str = "\
Prefer spyc's `search_content`/`search_paths` and `git_status`/`git_log`/`git_diff` \
over shell equivalents. Use its full worktree tools, including `clean_worktree`; \
never run `git worktree`.\n\
Call `get_spyc_context` first: `pane` is your tab; other fields describe the user's \
view. Reads default to the focused column; pass `root` for another worktree.\n\
Before editing, `claim_worktree` and `register_scope`; release claims when done. \
Before removing a tree, `list_worktrees` and skip others' claims.\n\
Use `report_status` on turn changes: `working`, `blocked` when waiting for user \
input, then `done` — or `waiting` with a `note` if background work you started \
will wake you.\n\
`post_to_board` when you start, finish or are stuck.\n\
See the spyc skill for workflows and tool descriptions for arguments.";
const CONTEXT_URI: &str = "spyc://context";

/// The least the stdio proxy waits on a server response (and on a write), so a
/// wedged / silent / panicked server thread surfaces as a clean JSON-RPC error
/// to the agent instead of hanging it. A tool call the server may take longer
/// over is waited out for longer (`deadline::proxy_wait`).
const PROXY_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Append a line to `<state>/mcp.log` for debugging MCP connection issues.
/// Owner-only (0600) in the XDG state dir — not the old world-readable,
/// symlink-followable `/tmp/spyc-mcp.log`.
pub fn mcp_log(msg: &str) {
    use std::io::Write;
    if let Some(mut f) = crate::state::open_state_file_append("mcp.log") {
        let _ = writeln!(f, "spyc-mcp: {msg}");
    }
}

/// Whether to log full MCP message/response *bodies* (opt-in). Off by
/// default: a `get_file_content` response is the entire file text, so
/// logging bodies mirrors every file the agent reads into the log, and every
/// word it posts on a board (`post_to_board`). Set
/// `SPYC_MCP_DEBUG=1` to include bodies when diagnosing a protocol issue.
fn log_bodies() -> bool {
    std::env::var_os("SPYC_MCP_DEBUG").is_some_and(|v| !v.is_empty() && v != "0")
}

// ── Shared JSON-RPC dispatch ────────────────────────────────────

/// spyc's per-user state directory, holding the MCP socket and the
/// trusted-root sidecars — all owner-private; an attacker who can only plant
/// files in a *cloned repo* cannot write here.
///
/// Delegates to [`crate::state::state_root`] so there is exactly ONE resolver.
/// This used to read `$HOME` directly and ignore `$XDG_STATE_HOME`, which split
/// state across two directories for anyone who sets it: the socket and sidecars
/// landed in `~/.local/state/spyc` while marks, harpoon, and frecency went to
/// `$XDG_STATE_HOME/spyc` — and the sidecar's "owner-private, attacker can't
/// forge it" argument was being made about a path the rest of the program
/// wasn't using.
///
/// `None` when neither `$XDG_STATE_HOME` nor `$HOME` is set. Callers **decline
/// the feature** rather than inventing a fallback: the old code fell back to a
/// world-readable bare `/tmp`, where predictable socket and sidecar names invite
/// squatting. No MCP is a better failure than MCP on an untrustworthy path.
pub fn state_dir() -> Option<PathBuf> {
    crate::state::state_root()
}

/// Socket path for a given PID: `<state_dir>/mcp-<pid>.sock`.
/// `None` when [`state_dir`] is — see there.
pub fn socket_path_for(pid: u32) -> Option<PathBuf> {
    socket_path_in(state_dir(), pid)
}

/// [`socket_path_for`] with the state dir injected, so the absent-state-dir
/// branch is testable without mutating the environment (the same trick
/// [`root_marker_path_in`] uses). `None` in, `None` out — the caller declines
/// the feature rather than inventing a location.
fn socket_path_in(state_dir: Option<PathBuf>, pid: u32) -> Option<PathBuf> {
    Some(state_dir?.join(format!("mcp-{pid}.sock")))
}

/// Trusted-root sidecar path for a PID, in the given state dir:
/// `<state_dir>/mcp-<pid>.root`. The running spyc writes the directory
/// it is rooted at here (next to its socket), and rewrites it when the root
/// moves; it is discovery's only record of where a spyc is rooted, so nothing
/// an attacker can write into a repo takes part.
/// Parameterized on `state_dir` so tests can inject a temp dir (no env).
pub fn root_marker_path_in(state_dir: &Path, pid: u32) -> PathBuf {
    state_dir.join(format!("mcp-{pid}.root"))
}

/// Ask the spyc with `pid` to `:upgrade`: `spyc attach` from a newer install,
/// once the user said yes, with the session's `token`, waiting up to `wait`
/// for the answer. `Ok` once it has said it is upgrading; an error says why
/// it won't, or that it predates the question (#1408).
pub fn ask_upgrade(pid: u32, token: &[u8], wait: std::time::Duration) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let sock = socket_path_for(pid).context("no state directory for spyc's socket")?;
    let reply = request_within(
        &sock,
        protocol::UPGRADE_METHOD,
        &control_params(token),
        wait,
    )?;
    if reply["error"]["code"] == -32601 {
        anyhow::bail!("its spyc predates answering an upgrade: attach, then `:upgrade` in it");
    }
    if reply["error"]["code"] == protocol::LOOP_DIDNT_ANSWER {
        let why = reply["error"]["message"]
            .as_str()
            .unwrap_or("its loop didn't answer");
        return Err(anyhow::anyhow!("{why}"))
            .context(NoAnswer(protocol::UPGRADE_METHOD.to_owned()));
    }
    if let Some(why) = reply["error"]["message"].as_str() {
        anyhow::bail!("{why}");
    }
    anyhow::ensure!(
        reply["result"]["upgrading"] == true,
        "its spyc's answer names no upgrade: {reply}"
    );
    Ok(())
}

/// How long `spyc attach` waits for a spyc's answer to an upgrade, and
/// `spyc shutdown` for the archives with unwritten changes: past the socket
/// thread's own waits for its loop, on the token and on the request.
pub const UPGRADE_ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// A control request's parameters: the session's `token`, which its spyc
/// requires (#1406).
fn control_params(token: &[u8]) -> serde_json::Value {
    serde_json::json!({ "token": String::from_utf8_lossy(token) })
}

/// The archives with unwritten changes in the spyc of `pid`, for
/// `spyc shutdown`'s question, with the session's `token`. `Ok(None)` from a
/// spyc that predates the question; an error says why it didn't answer.
pub fn ask_unwritten(
    pid: i32,
    token: &[u8],
) -> anyhow::Result<Option<Vec<crate::mcp_cmd::UnwrittenArchive>>> {
    use anyhow::Context as _;
    let pid = u32::try_from(pid).context("a spyc's pid is positive")?;
    let sock = socket_path_for(pid).context("no state directory for spyc's socket")?;
    let params = control_params(token);
    let reply = request_within(
        &sock,
        protocol::UNWRITTEN_METHOD,
        &params,
        UPGRADE_ANSWER_WAIT,
    )?;
    if reply["error"]["code"] == -32601 {
        return Ok(None);
    }
    if let Some(why) = reply["error"]["message"].as_str() {
        anyhow::bail!("{why}");
    }
    let archives = &reply["result"]["archives"];
    anyhow::ensure!(archives.is_array(), "its answer names no archives: {reply}");
    Ok(Some(protocol::archives(archives)))
}

/// Have the spyc of `pid` save its session and quit, ending its tabs, as
/// `:q` would (`spyc shutdown`), with the session's `token`, dropping the
/// unwritten changes to the archives `drop`, as [`ask_unwritten`] gave them,
/// and no others.
pub fn ask_shutdown(
    pid: i32,
    token: &[u8],
    drop: &[crate::mcp_cmd::UnwrittenArchive],
) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let pid = u32::try_from(pid).context("a spyc's pid is positive")?;
    let sock = socket_path_for(pid).context("no state directory for spyc's socket")?;
    request_shutdown(&sock, token, drop)
}

/// How long `spyc shutdown` and `spyc attach` wait for a spyc's answer: the
/// socket thread answers a shutdown before the loop acts on it, and
/// `spyc/behind` from what the loop publishes (`behind`).
const SHUTDOWN_ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// A spyc's answer to `spyc/behind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behind {
    /// Whether it finds a newer spyc installed where it runs from, as
    /// `:upgrade` would.
    pub replaced: bool,
    /// The path it runs from, as it read it at its start: compared, never
    /// run.
    pub runs_from: PathBuf,
    /// Its version; `None` from one that predates saying it.
    pub version: Option<crate::version_order::Version>,
}

/// The answer of the spyc of `pid` to whether a newer spyc is installed
/// where it runs from, and that path. `Ok(None)` when it can't say: a spyc
/// that predates the question, or whose answer names no path (one that
/// predates the path, or runs from a path that isn't UTF-8). An error when
/// none answers, saying why: its socket not reached, or [`NoAnswer`], which
/// its socket thread's word that the loop didn't answer is too, never a spyc
/// that predates the question (#1991).
pub fn ask_behind(pid: u32) -> anyhow::Result<Option<Behind>> {
    use anyhow::Context as _;
    let sock = socket_path_for(pid).context("no state directory for spyc's socket")?;
    let reply = request(&sock, protocol::BEHIND_METHOD, &serde_json::Value::Null)?;
    if reply["error"]["code"] == -32000 {
        let why = reply["error"]["message"]
            .as_str()
            .unwrap_or("its loop didn't answer");
        return Err(anyhow::anyhow!("{why}")).context(NoAnswer(protocol::BEHIND_METHOD.to_owned()));
    }
    let answer = &reply["result"];
    Ok(answer["behind"]
        .as_bool()
        .zip(answer["path"].as_str())
        .map(|(replaced, path)| Behind {
            replaced,
            runs_from: PathBuf::from(path),
            version: answer["version"].as_str().and_then(|v| v.parse().ok()),
        }))
}

/// Whether the running spyc of `pid` holds each of the jars at `sockets`,
/// as it answers `spyc/holds` within `wait` (#2037): `Ok` only with its
/// answer, one bool a jar, in order. Any other reply is an error: no answer
/// ([`NoAnswer`], or it couldn't be reached), an error it answered with (a
/// spyc that predates the question, a loop that didn't answer its socket
/// thread), or an answer of another shape.
pub fn ask_holds(
    pid: u32,
    sockets: &[&str],
    wait: std::time::Duration,
) -> anyhow::Result<Vec<bool>> {
    use anyhow::Context as _;
    let sock = socket_path_for(pid).context("no state directory for spyc's socket")?;
    holds_at(&sock, sockets, wait)
}

/// [`ask_holds`] of the spyc at `sock`.
fn holds_at(sock: &Path, sockets: &[&str], wait: std::time::Duration) -> anyhow::Result<Vec<bool>> {
    use anyhow::Context as _;
    let params = serde_json::json!({ "sockets": sockets });
    let reply = request_within(sock, protocol::HOLDS_METHOD, &params, wait)?;
    if let Some(error) = reply.get("error") {
        anyhow::bail!("its spyc answered {}: {error}", protocol::HOLDS_METHOD);
    }
    let holds: Vec<bool> = (reply["result"]["holds"].as_array())
        .and_then(|holds| holds.iter().map(serde_json::Value::as_bool).collect())
        .with_context(|| format!("its spyc's answer names no jars it holds: {reply}"))?;
    anyhow::ensure!(
        holds.len() == sockets.len(),
        "its spyc answered for {} jar(s), asked of {}: {reply}",
        holds.len(),
        sockets.len()
    );
    Ok(holds)
}

/// The jar sockets a `spyc/holds` request names in `params.sockets`; `None`
/// when that isn't a list of paths.
fn asked_jars(params: &serde_json::Value) -> Option<Vec<PathBuf>> {
    (params["sockets"].as_array()?.iter())
        .map(|s| s.as_str().map(PathBuf::from))
        .collect()
}

/// How long `:attach project` waits for the other spyc to let its session go:
/// past the socket thread's own wait for its loop.
pub const RELEASE_ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a spyc that answered `spyc/release` waits for the word that its
/// answer was written: [`RELEASE_ANSWER_WAIT`], the asker's own wait, or in
/// a debug build `SPYC_RELEASE_ANSWER_WAIT_MS`, for a test that holds the
/// write. A release build reads no environment for it.
#[cfg(debug_assertions)]
pub fn release_answer_wait() -> std::time::Duration {
    spyc_jar::knobs::var("SPYC_RELEASE_ANSWER_WAIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(RELEASE_ANSWER_WAIT, std::time::Duration::from_millis)
}

#[cfg(not(debug_assertions))]
pub const fn release_answer_wait() -> std::time::Duration {
    RELEASE_ANSWER_WAIT
}

/// Have the spyc of `pid` let its session go (`:attach project`): saved as
/// no running spyc's, its jars let go, and spyc gone, asked with the
/// session's `token`. The saved file's id.
pub fn ask_release(pid: u32, token: &[u8]) -> anyhow::Result<u64> {
    use anyhow::Context as _;
    let sock = socket_path_for(pid).context("no state directory for spyc's socket")?;
    let reply = request_within(
        &sock,
        protocol::RELEASE_METHOD,
        &control_params(token),
        RELEASE_ANSWER_WAIT,
    )?;
    if reply["error"]["code"] == -32601 {
        anyhow::bail!("its spyc predates `:attach project`: have it `:upgrade` first");
    }
    if let Some(why) = reply["error"]["message"].as_str() {
        anyhow::bail!("{why}");
    }
    reply["result"]["session"]
        .as_u64()
        .with_context(|| format!("its spyc's answer names no session: {reply}"))
}

/// Send the spyc at `sock` the request `method` with `params` (none when
/// null) and read its reply, within [`SHUTDOWN_ANSWER_WAIT`].
fn request(
    sock: &Path,
    method: &str,
    params: &serde_json::Value,
) -> anyhow::Result<serde_json::Value> {
    request_within(sock, method, params, SHUTDOWN_ANSWER_WAIT)
}

/// [`request`], within `wait`.
fn request_within(
    sock: &Path,
    method: &str,
    params: &serde_json::Value,
    wait: std::time::Duration,
) -> anyhow::Result<serde_json::Value> {
    use anyhow::Context as _;
    let stream = reach(sock).with_context(|| format!("reach the spyc at {}", sock.display()))?;
    request_on(stream, method, params, wait)
}

/// [`request_within`], on a connection already made.
fn request_on(
    mut stream: UnixStream,
    method: &str,
    params: &serde_json::Value,
    wait: std::time::Duration,
) -> anyhow::Result<serde_json::Value> {
    use anyhow::Context as _;
    use spyc_jar::client::{Timeout, set_timeout_unless_closed};
    set_timeout_unless_closed(&stream, Timeout::Read, wait)?;
    connected(method);
    let mut msg = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": method });
    if !params.is_null() {
        msg["params"] = params.clone();
    }
    framing::send_message(&mut stream, &msg.to_string())
        .with_context(|| format!("send spyc {method}"))?;
    let answer = framing::read_lsp_message(&mut std::io::BufReader::new(stream))
        .with_context(|| NoAnswer(method.to_owned()))?;
    serde_json::from_str(&answer).with_context(|| NoAnswer(method.to_owned()))
}

/// A debug build's pause point for a request to `method`, connected and
/// not yet sent (`crate::pause`): `look.<n>` for this process's `n`th
/// `spyc/behind`, `spyc attach`'s looks in their order, and
/// `upgrade.connected` for its `spyc/upgrade` (#1991).
#[cfg(debug_assertions)]
fn connected(method: &str) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static LOOKS: AtomicUsize = AtomicUsize::new(0);
    const LOOK: [&str; 4] = ["look.1", "look.2", "look.3", "look.4"];
    if method == protocol::BEHIND_METHOD
        && let Some(point) = LOOK.get(LOOKS.fetch_add(1, Ordering::SeqCst)).copied()
    {
        crate::pause::at(point);
    } else if method == protocol::UPGRADE_METHOD {
        crate::pause::at("upgrade.connected");
    }
}

#[cfg(not(debug_assertions))]
const fn connected(_: &str) {}

/// A request sent whose answer never came, came in a form that can't be
/// read, or came as its socket thread's word that the loop didn't answer in
/// time (`protocol::LOOP_DIDNT_ANSWER`): the spyc may have acted on it or
/// not, and the asker can't tell which. Context on the error a request returns, found with
/// `downcast_ref`.
#[derive(Debug)]
pub struct NoAnswer(String);

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no answer from spyc to {}", self.0)
    }
}

/// Ask the spyc at `sock` to shut down, with the session's `token`, dropping
/// the unwritten changes to `drop`, and read its answer.
fn request_shutdown(
    sock: &Path,
    token: &[u8],
    drop: &[crate::mcp_cmd::UnwrittenArchive],
) -> anyhow::Result<()> {
    let mut params = control_params(token);
    params["drop"] = serde_json::json!(drop);
    let reply = request(sock, protocol::SHUTDOWN_METHOD, &params)?;
    if reply["error"]["code"] == -32601 {
        anyhow::bail!(
            "its spyc predates `spyc shutdown`: attach to it and `:q`, or have it `:upgrade` first"
        );
    }
    anyhow::ensure!(
        reply.get("error").is_none(),
        "spyc refused the shutdown: {}",
        reply["error"]
    );
    Ok(())
}

pub fn socket_path() -> Option<PathBuf> {
    socket_path_for(std::process::id())
}

mod answer;
mod arguments;
mod behind;
mod config;
mod deadline;
pub mod far;
mod follow;
mod framing;
pub mod git_reads;
mod hooks;
mod let_go;
mod moved;
mod pane_spyc;
mod parked;
mod protocol;
mod proxy;
/// Root-based readers (git/fs/file) shared with the Lua engine's live-read API
/// (`src/lua/api.rs`). Every reader here is root-scoped and thread-safe (reads
/// fs/gix directly, no `App`), so the off-main-thread Lua worker calls them the
/// same way the off-loop MCP tool handlers do. `pub` (not `pub(crate)`) is the
/// house convention for a free item in the private `mcp` module — clippy's
/// `redundant_pub_crate` flags the narrower form; crate-external reach is still
/// gated by `mcp` being private.
pub mod readers;
mod server;
pub mod statusline;
pub mod tool_schemas;

pub use behind::{leaving_for_upgrade, publish_behind, restarting};
pub use config::{
    MANAGED_MCP_PATHS, MANAGED_SETTINGS_PATHS, PANE_ENV, Removal, enterprise_allows_spyc_in,
    enterprise_defines_spyc_in, mcp_json_with_spyc, mcp_json_without_spyc,
};
#[cfg(test)]
pub use hooks::with_search_path;
pub use hooks::{
    agy_hooks_without_spyc, claude_hooks_without_spyc, codex_hooks_json_with_spyc,
    codex_hooks_json_without_spyc, find_on_path, merged_agy_status_hooks_json,
    merged_status_hooks_json, spyc_binary,
};
pub use let_go::{
    By, DetachAsk, Kept, Moved, Taker, ask as ask_detach, can_be_asked, is_older, listens,
};
pub use moved::{panes_moved, panes_returned};
pub use protocol::held_at_most;
pub use server::{cleanup_socket, record_roots, start_socket_server, sweep_orphan_root_markers};

use proxy::{Alone, Start};
use server::{discover_live_socket, run_direct, run_inert, run_proxy};

/// What `spyc --mcp` inherited from its agent's pane: that pane's spyc socket,
/// its tab, and that spyc's context file.
#[derive(Default)]
struct PaneEnv {
    sock: Option<PathBuf>,
    pane_id: Option<String>,
    context: Option<PathBuf>,
    /// The pane's jar, which names the spyc that owns it now.
    jar: Option<PathBuf>,
}

impl PaneEnv {
    fn from_process() -> Self {
        let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
        Self {
            sock: var("SPYC_MCP_SOCK").map(PathBuf::from),
            pane_id: var("SPYC_PANE_ID"),
            context: var(context::CONTEXT_ENV_VAR).map(PathBuf::from),
            jar: var("SPYC_JAR_SOCKET").map(PathBuf::from),
        }
    }
}

/// Who `spyc --mcp` is serving, which decides what it may reach.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    /// An agent spyc launched, which carries its pane's env: the spyc that has
    /// that pane ([`pane_spyc`]), else read-only tools in place until one does.
    /// With a socket named and no pane, as an old `.mcp.json` does: that
    /// socket's spyc, else the one rooted at its directory, else read-only
    /// tools.
    Launched,
    /// A session codex's shared daemon started, which may or may not be one
    /// spyc launched: the spyc rooted at the session's directory, else nothing.
    SharedDaemon,
    /// An agent started outside spyc: nothing. spyc's entry can live in an
    /// agent's user configuration, so it starts in every session of that agent.
    Outside,
}

/// Under codex's shared daemon the inherited env names whichever tab started
/// the daemon, possibly in another spyc, so `env` is empty there.
const fn route(env: &PaneEnv, under_daemon: bool) -> Route {
    if env.sock.is_some() || env.pane_id.is_some() {
        Route::Launched
    } else if under_daemon {
        Route::SharedDaemon
    } else {
        Route::Outside
    }
}

/// The *effective* report state, given the hook's configured state and the
/// agent event JSON piped to the hook's stdin:
///
/// - a `Notification` whose `notification_type` is `idle_prompt` ("Claude is
///   waiting for your input") is the agent **finished and waiting** — that's
///   `done` (the calm teal square), NOT `blocked` (the alarming red "needs me"
///   square). Without it an idle agent flips to a false-red square after
///   Claude's ~60s idle nudge. A `permission_prompt` Notification (and the
///   `PermissionRequest` event, which fires for real tool-permission prompts)
///   keeps `blocked`.
/// - a `Stop` whose payload lists in-flight background work or a scheduled
///   wakeup (Claude Code's `background_tasks` / `session_crons`, or agy's
///   `fullyIdle: false`) is not finished: the agent resumes by itself when that
///   work wakes it, so `done` becomes `waiting`.
/// - an agy `Stop` whose `terminationReason` is `USER_CANCELED` (when no
///   background work is pending) is a cancelled turn, so `done` becomes `idle`
///   rather than lighting the finished square or pinging.
///
/// An empty or unparseable payload leaves the configured state unchanged. Pure
/// + tested.
pub fn effective_report_state<'a>(configured: &'a str, hook_payload: &str) -> &'a str {
    let Some(event) = crate::agent::status_hook::StatusHookEvent::from_payload(hook_payload) else {
        return configured;
    };
    match (configured, event.hook_event_name.as_str()) {
        ("blocked", "Notification")
            if event.notification_type.as_deref() == Some("idle_prompt") =>
        {
            "done"
        }
        ("done", "Stop") if event.wakes_pending() == Some(true) => "waiting",
        ("done", "Stop") if event.user_cancelled() => "idle",
        _ => configured,
    }
}

/// Extract the agent's live conversation UUID from a status-hook stdin payload.
/// `None` when the payload is empty / unparseable / lacks the field — the
/// reporter then simply omits it. A live-reported id lets `save_session` resume
/// the exact conversation instead of guessing by spawn proximity.
///
/// Two spellings, because the agents disagree: claude puts `session_id` in every
/// hook event, agy uses camelCase `conversationId` (protojson — its whole payload
/// is camelCase). Checked in that order; a payload carrying both is not a case
/// that arises, since only one agent produces any given payload.
pub fn session_id_from_hook_payload(payload: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(payload).ok()?;
    ["session_id", "conversationId"]
        .into_iter()
        .filter_map(|key| v[key].as_str())
        .find(|s| !s.is_empty())
        .map(String::from)
}

/// Connect to the spyc whose MCP socket is `sock`, through
/// `state::private::connect`: never to a socket another user bound, or one in
/// a directory spyc doesn't trust. A refusal is said on stderr, which the
/// agent keeps in its MCP log, and in spyc's own.
pub fn reach(sock: &Path) -> std::io::Result<UnixStream> {
    crate::state::private::connect(sock).inspect_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            mcp_log(&format!("refused {}: {e}", sock.display()));
            crate::stderr_capture::say(format_args!("spyc: {e}"));
        }
    })
}

/// Where a status report goes: the spyc that owns the pane's `jar` now, else
/// the socket the launching spyc named, else the live spyc rooted above `cwd`,
/// found the way the proxy finds it. The named socket is dead when spyc
/// restarted under an agent that outlived it, and the restored tab kept the
/// agent's pane id. Discovery needs that id: without one the report would land
/// on whatever tab is focused. No named socket means spyc didn't launch this
/// agent, so nothing is reported. Nor is anything beside a jar that names no
/// spyc within reach and isn't known to be the pane's
/// ([`pane_spyc::isnt_the_panes`]): the pane may be the one the agent's own
/// spyc runs in, and another agent's.
fn report_stream(
    env_sock: &str,
    pane_id: Option<&str>,
    cwd: &Path,
    jar: Option<&Path>,
) -> Option<UnixStream> {
    if env_sock.is_empty() {
        return None;
    }
    // The pane's jar names the spyc that owns it now, which a crash, a
    // handover or an upgrade may have changed since the agent's env was set.
    // Like discovery, only for a report that names its pane.
    let named = pane_id.filter(|id| !id.is_empty());
    if let Some((jar, pane)) = jar.zip(named) {
        let whose = crate::pane::jar::whose(jar).ok();
        let another = pane_spyc::isnt_the_panes(whose.as_ref(), jar, pane);
        let owner = whose.and_then(|whose| whose.owner);
        let stream = owner.and_then(|owner| reach(&owner).ok());
        if stream.is_some() || another {
            return stream;
        }
    }
    reach(Path::new(env_sock))
        .ok()
        .or_else(|| named.and_then(|_| discover_live_socket(cwd)))
}

/// Whether this process runs under codex's shared daemon, whose children
/// inherit the `SPYC_PANE_ID` of whichever codex started it: an id naming some
/// other tab, which a report would light or a connection would answer for.
pub fn under_codex_shared_daemon() -> bool {
    // From the parent: this process's own entry is the likeliest to be
    // unreadable while it starts, and it is never the daemon.
    crate::proc_group::has_ancestor(std::os::unix::process::parent_id(), |_, argv| {
        crate::agent::is_codex_shared_daemon(argv)
    })
}

/// Where `spyc --status-trace` records its pid. An installed hook's command
/// can't carry the switch: codex hashes the command to keep the user's trust in
/// the hook, and claude collapses identical handlers across settings files, so
/// the command stays the same whether or not anyone traces.
const STATUS_TRACE_FILE: &str = "status-trace";

/// Trace the status reports of every agent, for as long as this spyc runs
/// (`spyc --status-trace`).
pub fn start_status_trace() {
    if let Some(dir) = state_dir() {
        let pid = std::process::id().to_string();
        let _ = crate::state::private::write(&dir.join(STATUS_TRACE_FILE), pid.as_bytes());
    }
}

/// Stop tracing, if this spyc is the one that started it.
pub fn stop_status_trace() {
    if status_trace_pid() == Some(std::process::id())
        && let Some(dir) = state_dir()
    {
        let _ = crate::state::private::remove(&dir.join(STATUS_TRACE_FILE));
    }
}

fn status_trace_pid() -> Option<u32> {
    let text = crate::state::private::read_to_string(&state_dir()?.join(STATUS_TRACE_FILE)).ok()?;
    text.trim().parse().ok()
}

/// Whether a live spyc asked for status reports to be traced. A spyc that
/// exited without stopping (a crash, `SIGTERM`) leaves its pid behind, and a
/// dead pid traces nothing.
fn status_trace_requested() -> bool {
    status_trace_pid().is_some_and(crate::sysinfo::pid_alive)
}

/// Agent status-hook reporter (`spyc --report-status <state>`): a one-shot that
/// pings the running spyc so it can set this pane's activity dot. Reads
/// `SPYC_MCP_SOCK` (the socket) + `SPYC_PANE_ID` (which tab) from the
/// environment — both injected into the agent pane by spyc and inherited by the
/// agent's lifecycle hook.
///
/// **Best-effort and silent by contract:** it runs *inside* the agent's hook,
/// so a missing socket / dead spyc / wedged server must NEVER error or block
/// the agent — every failure path just returns. A tight 2 s IO timeout (far
/// below the proxy's 20 s) bounds the worst case so the hook can't stall the
/// agent's turn.
pub fn report_status_to_socket(state: &str, trace: bool) {
    use std::io::{BufRead, BufReader};
    const REPORT_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

    // Opt-in diagnostic trace: a live `spyc --status-trace`, or the
    // `--status-trace` argument hooks installed by older spycs carry. OFF by
    // default: this reporter fires on every agent turn, so always-on would spam
    // mcp.log. When on, it logs each invocation + the env it actually saw,
    // distinguishing a hook that FIRED-but-couldn't-reach (no SPYC_MCP_SOCK)
    // from one that never fired. `grep report-status mcp.log`.
    let trace = trace || status_trace_requested();
    let trace_log = |msg: &str| {
        if trace {
            mcp_log(msg);
        }
    };

    let sock = std::env::var("SPYC_MCP_SOCK").unwrap_or_default();
    let pane_id = std::env::var("SPYC_PANE_ID").ok();
    trace_log(&format!(
        "report-status: state={state} SPYC_MCP_SOCK={} SPYC_PANE_ID={}",
        if sock.is_empty() {
            "MISSING"
        } else {
            sock.as_str()
        },
        if pane_id.as_deref().unwrap_or("").is_empty() {
            "MISSING"
        } else {
            "set"
        },
    ));
    // Hooks close stdin after sending JSON. Read the complete document while
    // retaining only bounded root metadata; truncating large tool arguments
    // erases the event/correlation fields and can create false legacy blocks.
    // A manual terminal invocation must still never wait for hook input.
    let payload = {
        use std::io::IsTerminal;
        let stdin = std::io::stdin();
        if stdin.is_terminal() {
            String::new()
        } else {
            crate::agent::status_hook::read_payload(stdin.lock()).unwrap_or_default()
        }
    };
    let mut hook_event = crate::agent::status_hook::StatusHookEvent::from_payload(&payload);
    // An idle Notification means "finished, waiting" → `done`, not the alarming
    // `blocked` square (the false-red-on-idle bug); permission stays `blocked`.
    let state = effective_report_state(state, &payload);
    // What the tool acts on goes to spyc with a `blocked` report alone, which
    // keeps it only under `[notify] blocked_detail`, and so does the hash of the
    // call; the trace never has either.
    let (detail, call) = hook_event
        .as_mut()
        .map(|event| (event.detail.take(), event.call.take()))
        .filter(|_| state == "blocked")
        .unwrap_or_default();
    if trace {
        trace_log(&format!(
            "report-status: hook metadata: {}",
            serde_json::json!(hook_event)
        ));
    }
    if let Some(event) = hook_event.as_mut() {
        event.detail = detail;
        event.call = call;
    }
    // Piggyback the agent's live session id (from the same hook stdin) so spyc
    // can pin this pane's exact conversation for `-r` restore.
    let session_id = session_id_from_hook_payload(&payload);
    let (claude_home, claude_credential) = claude_environment(&trace_log);
    if trace {
        trace_log(&format!("report-status: effective state={state}"));
        if session_id.is_some() {
            trace_log("report-status: session_id=set");
        }
    }
    if pane_id.is_some() {
        let under = under_codex_shared_daemon();
        trace_log(&format!(
            "report-status: under codex's shared daemon: {under}"
        ));
        if under {
            trace_log(
                "report-status: SPYC_PANE_ID names whichever tab started that daemon; not reporting",
            );
            return;
        }
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let jar = std::env::var_os("SPYC_JAR_SOCKET").map(PathBuf::from);
    let Some(mut stream) = report_stream(&sock, pane_id.as_deref(), &cwd, jar.as_deref()) else {
        trace_log(&format!("report-status: no live spyc for {sock}"));
        return;
    };
    let _ = stream.set_read_timeout(Some(REPORT_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(REPORT_IO_TIMEOUT));
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "report_status",
            "arguments": {
                "status": state, "pane_id": pane_id, "session_id": session_id,
                "claude_home": claude_home, "claude_credential": claude_credential,
                "hook_event": hook_event,
            },
        },
    })
    .to_string();
    // The socket server reads Content-Length-framed messages (`read_lsp_message`,
    // same framing the proxy forwards). A bare newline-delimited line has no
    // `Content-Length` header, so the server never parses it and the report is
    // silently dropped — which is why hook-driven reports never moved the dot,
    // while MCP-tool calls (routed through the framing proxy) did. Frame it the
    // same way via `send_message` (which also flushes).
    if framing::send_message(&mut stream, &req).is_err() {
        trace_log("report-status: write FAILED");
        return;
    }
    trace_log(&format!("report-status: sent state={state}"));
    // Read the one-line reply so spyc has applied the command before we exit —
    // closing the socket immediately would otherwise race the main-loop apply.
    // Best-effort: a timeout/EOF here doesn't matter, the command is queued.
    let mut line = String::new();
    let _ = BufReader::new(stream).read_line(&mut line);
}

/// What the hook sees of claude's own environment, a wrapper's included, that
/// spyc can't: the Claude home its conversation is filed under (#917), and,
/// for one of Claude Code's hooks (run with `CLAUDECODE=1`), the credential
/// its requests go out with. The trace names the credential, never the home.
fn claude_environment(
    trace_log: &dyn Fn(&str),
) -> (
    Option<PathBuf>,
    Option<crate::agent::claude_credential::Credential>,
) {
    let home = std::env::var_os("CLAUDE_CONFIG_DIR")
        .and_then(|dir| crate::agent::claude_home::from_config_dir(&dir));
    let credential = (std::env::var("CLAUDECODE").as_deref() == Ok("1"))
        .then(crate::agent::claude_credential::detect);
    if home.is_some() {
        trace_log("report-status: claude_home=set");
    }
    if let Some(credential) = credential {
        trace_log(&format!("report-status: credential={}", credential.label()));
    }
    (home, credential)
}

/// Run the stdio MCP server, as [`route`] decides:
/// 1. In a pane, the spyc that has it ([`pane_spyc::spyc_of`]), and read-only
///    tools in place until one does: never another project's spyc (#2066).
/// 2. With no pane named, `$SPYC_MCP_SOCK`, then project-scoped discovery: the
///    live spycs whose recorded root (`mcp-<pid>.root`) contains the agent's
///    directory, nearest first.
/// 3. With none, read-only tools in place for an agent whose env names a
///    socket; for any other, a server with no tools.
pub fn run(project_root: PathBuf) -> anyhow::Result<()> {
    let under_daemon = under_codex_shared_daemon();
    let env = if under_daemon {
        mcp_log("stdio: under codex's shared daemon; ignoring the SPYC_* it inherited");
        PaneEnv::default()
    } else {
        PaneEnv::from_process()
    };
    let route = route(&env, under_daemon);
    if route == Route::Outside {
        mcp_log("stdio: no spyc launched this agent; serving no tools");
        return run_inert();
    }
    let (pane, cwd, jar) = (
        env.pane_id.as_deref(),
        Some(project_root.as_path()),
        env.jar.as_deref(),
    );
    let context = env
        .context
        .clone()
        .unwrap_or_else(|| context::context_path(&project_root));
    if pane.is_some() || jar.is_some() {
        let look = || pane_spyc::spyc_of(&env, &project_root);
        let start = match look() {
            Ok(spyc) => Start::Spyc(spyc),
            Err(why) => {
                mcp_log("stdio: no spyc has this pane; reading in place until one does");
                Start::Alone(Alone {
                    look: &look,
                    last: Some(why),
                    context: &context,
                })
            }
        };
        return run_proxy(start, pane, cwd, jar);
    }
    if let Some(sock) = &env.sock {
        mcp_log(&format!("stdio: trying env socket {}", sock.display()));
        if let Ok(stream) = reach(sock) {
            mcp_log("stdio: connected via env socket, proxying");
            return run_proxy(Start::Spyc(stream), None, cwd, None);
        }
    }
    if let Some(stream) = discover_live_socket(&project_root) {
        return run_proxy(Start::Spyc(stream), None, cwd, None);
    }
    if route == Route::SharedDaemon {
        mcp_log("stdio: no spyc rooted at this codex session; serving no tools");
        return run_inert();
    }
    mcp_log("stdio: no live socket found, running direct JSONL");
    run_direct(context)
}

#[cfg(test)]
pub mod test_support;
#[cfg(test)]
mod tests;
