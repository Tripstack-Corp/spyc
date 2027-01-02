//! Unix-socket transport: discovery, the listener/serve loop, the stdio
//! proxy, and connection handling. Split out of mcp.rs verbatim.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use spyc_jar::awaited::AwaitedIdle;

use crate::mcp_cmd::{McpCommand, McpRequest};

use super::framing::read_lsp_message;
use super::pane_spyc::Unfound;
use super::parked::Line;
use super::protocol::{CWD_META, Caller, PANE_ID_META, dispatch_for};
#[cfg(test)]
pub(super) use super::proxy::proxy_following;
use super::proxy::{Start, proxy_from};
use super::{
    PROXY_IO_TIMEOUT, mcp_log, root_marker_path_in, socket_path, socket_path_for, state_dir,
};

/// Project-scoped discovery: the running spycs whose root contains
/// `caller_cwd`, read from their `mcp-<pid>.root` sidecars, nearest root
/// first. Only the nearest root with a live pid gives candidates; we never
/// aggregate across levels, so a parent-dir spyc doesn't shadow a child-dir
/// one, though that one refuses. A level whose every spyc has gone is passed
/// over, its sockets and sidecars removed (#2066). For an agent with no pane,
/// whose directory is what counts; a pane's proxy uses [`discover_spyc`].
///
/// Why this shape: prior to this fix, discovery scanned every socket
/// in `~/.local/state/spyc/` and returned the first connectable one,
/// happily attaching a claude in project A to a spyc running in
/// project B (or even another user's spyc, depending on `$HOME`
/// scoping). Project-scoped discovery rules that out while keeping
/// the "claude launched outside the pane just works" ergonomic — as
/// long as it's launched somewhere inside the spyc instance's tree.
pub(super) fn discover_live_socket(caller_cwd: &Path) -> Option<UnixStream> {
    discover_spyc(caller_cwd, &|_| true)
}

/// [`discover_live_socket`], passing over each spyc whose socket `takes`
/// refuses.
pub(super) fn discover_spyc(
    caller_cwd: &Path,
    takes: &dyn Fn(&Path) -> bool,
) -> Option<UnixStream> {
    let dir = state_dir()?;
    for level in project_levels_in(caller_cwd, &dir) {
        mcp_log(&format!(
            "stdio: discover: {} project-scoped candidate(s) for {}",
            level.len(),
            caller_cwd.display(),
        ));
        match discover_among(&level, &dir, takes) {
            Found::Spyc(stream) => return Some(stream),
            Found::Busy => return None,
            Found::Gone => {}
        }
    }
    mcp_log(&format!(
        "stdio: discover: no spyc rooted at {} or above",
        caller_cwd.display(),
    ));
    None
}

/// What [`discover_among`] found of the spycs rooted at one directory.
enum Found {
    Spyc(UnixStream),
    /// None that answers, one of them live.
    Busy,
    /// None that runs, but for any passed over.
    Gone,
}

/// Connect to one of `pids`, the spycs recorded at one directory, whose socket
/// `takes` accepts, removing what each that has gone left in `state_dir`.
fn discover_among(pids: &[u32], state_dir: &Path, takes: &dyn Fn(&Path) -> bool) -> Found {
    let mut found = Found::Gone;
    for &pid in pids {
        let Some(sock) = socket_path_for(pid) else {
            continue;
        };
        mcp_log(&format!("stdio: discover trying {}", sock.display()));
        match super::reach(&sock) {
            Ok(_) if !takes(&sock) => {}
            Ok(stream) => {
                mcp_log(&format!(
                    "stdio: discovered live socket {} (pid {})",
                    sock.display(),
                    pid,
                ));
                return Found::Spyc(stream);
            }
            Err(e) => {
                // SPYC-TRAP(mcp-socket-gone-on-evidence): a refused connect
                // proves nothing (macOS refuses past a full listen queue); a
                // socket goes only once its pid names no process.
                let gone = !crate::sysinfo::pid_alive(pid);
                if gone {
                    let _ = crate::state::private::remove(&sock);
                    let _ = crate::state::private::remove(&root_marker_path_in(state_dir, pid));
                } else {
                    found = Found::Busy;
                }
                mcp_log(&format!(
                    "stdio: discover skip {}: {} (its spyc gone={gone})",
                    sock.display(),
                    e.kind(),
                ));
            }
        }
    }
    found
}

/// The pids of the spycs recorded in `state_dir` as rooted at `start` or
/// above, a list for each directory, nearest first.
///
/// Only the sidecars count. They live in the owner-private state dir, so
/// nothing a repository ships can name a spyc: a marker planted in a cloned
/// tree, the attack an in-tree marker invited, is never read. Roots and `start`
/// compare canonically, so a symlinked path finds the same spyc. A sidecar
/// lists one root per line, one per open project (#99), and the levels are
/// ranked across every line of every sidecar.
pub(super) fn project_levels_in(start: &Path, state_dir: &Path) -> Vec<Vec<u32>> {
    let start = std::fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
    let Ok(entries) = crate::state::private::list(state_dir) else {
        return Vec::new();
    };
    // By a root's depth, which names it: each is `start` or above it.
    let mut rooted: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for entry in entries {
        let Some(pid) = entry
            .name
            .to_str()
            .and_then(|n| n.strip_prefix("mcp-"))
            .and_then(|n| n.strip_suffix(".root"))
            .and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(recorded) = crate::state::private::read_to_string(&entry.path) else {
            continue;
        };
        for line in recorded.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let root = Path::new(line);
            let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            if start.starts_with(&root) {
                let depth = root.components().count();
                rooted.entry(depth).or_default().push(pid);
            }
        }
    }
    rooted.into_values().rev().collect()
}

/// Record `roots` as this process's in its sidecar, one per line and one per
/// open project (#99): discovery's only evidence of where a spyc is rooted.
/// Best-effort — a missing sidecar fails safe, leaving the spyc undiscovered
/// rather than misattributed.
fn write_root_marker(state_dir: &Path, roots: &[&Path]) {
    let lines: Vec<String> = roots
        .iter()
        // As given: discovery resolves both sides, and a root's disk may not
        // answer (#2675).
        .map(|root| root.to_string_lossy().into_owned())
        // A root with a newline in it would read back as two roots; refuse it.
        .filter(|line| !line.contains('\n'))
        .collect();
    let path = root_marker_path_in(state_dir, std::process::id());
    // A non-UTF-8 root would be stored lossily and later fail the
    // canonical compare → refuse; an acceptable (and safe) edge.
    // `0600`, as the socket is: the file holds only directory paths, but no
    // reason to show project roots to other local users.
    let _ = crate::state::private::write(&path, lines.join("\n").as_bytes());
}

/// Rewrite this process's recorded roots (#523, #99): a `spyc -r` that
/// restores a project elsewhere moves its root, and discovery must follow.
pub fn record_roots(roots: &[&Path]) {
    if let Some(dir) = state_dir() {
        write_root_marker(&dir, roots);
    }
}

/// Reap the sidecars and sockets of spycs that exited without tearing down
/// (SIGKILL, a crash), which would otherwise be discovery candidates forever,
/// and what one that ended as it restarted left to say it does.
/// Never touches a live pid's, ours included.
/// Listed and removed through the state directory's handle
/// (`crate::state::private`), so a link swapped in for it since spyc's start
/// removes nothing of anyone's.
pub fn sweep_orphan_root_markers(state_dir: &Path, our_pid: u32) -> usize {
    let Ok(entries) = crate::state::private::list(state_dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries {
        let Some(pid) = entry.name.to_str().and_then(|n| {
            let rest = n.strip_prefix("mcp-")?;
            rest.strip_suffix(".root")
                .or_else(|| rest.strip_suffix(".sock"))
                .or_else(|| rest.strip_suffix(".token"))
                .or_else(|| rest.strip_suffix(super::behind::RESTARTING))?
                .parse::<u32>()
                .ok()
        }) else {
            continue;
        };
        if pid == our_pid || crate::sysinfo::pid_alive(pid) {
            continue;
        }
        if crate::state::private::remove(&entry.path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Direct JSONL stdio server — no socket proxy — answering from the context
/// file at `context_path`.
#[allow(clippy::significant_drop_tightening)]
pub(super) fn run_direct(context_path: PathBuf) -> anyhow::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => {
                mcp_log("direct: stdin closed");
                break;
            }
            Ok(_) => {}
            Err(e) => {
                mcp_log(&format!("direct: stdin read error: {e}"));
                if e.kind() == io::ErrorKind::UnexpectedEof {
                    break;
                }
                return Err(e.into());
            }
        }
        let msg = line.trim();
        if msg.is_empty() {
            continue;
        }
        if let Some(answer) = answer_in_place(msg, &context_path, Unfound::NoSpyc)? {
            writeln!(writer, "{answer}")?;
            writer.flush()?;
        }
    }
    Ok(())
}

/// The read-only answer to `msg` from the context file at `context_path`, with
/// no spyc, as `unfound` says; `None` for a message that gets none.
pub(super) fn answer_in_place(
    msg: &str,
    context_path: &Path,
    unfound: Unfound,
) -> io::Result<Option<String>> {
    mcp_log(&format!("direct: recv ({} bytes)", msg.len()));
    // Dispatch writes Content-Length framed output, and an agent reads lines.
    let mut buf = Vec::new();
    dispatch_for(
        &mut buf,
        msg,
        context_path,
        None,
        &mut Caller::alone(unfound),
    )?;
    let framed = String::from_utf8_lossy(&buf);
    let body = framed.split_once("\r\n\r\n").map(|(_, body)| body);
    Ok(body.filter(|b| !b.is_empty()).map(|body| {
        mcp_log(&format!("direct: send ({} bytes)", body.len()));
        body.to_owned()
    }))
}

/// Serve an agent spyc didn't launch: a well-formed server with nothing in it,
/// so the agent reports no failure and is pointed at no tool.
pub(super) fn run_inert() -> anyhow::Result<()> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        if let Some(reply) = inert_reply(line.trim()) {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// The inert server's answer to one JSON-RPC message; `None` for a
/// notification or anything that isn't a request.
pub(super) fn inert_reply(msg: &str) -> Option<Value> {
    let request: Value = serde_json::from_str(msg).ok()?;
    let id = request.get("id")?.clone();
    let result = match request["method"].as_str()? {
        "initialize" => json!({
            "protocolVersion": super::PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": super::SERVER_NAME, "version": super::SERVER_VERSION },
        }),
        "tools/list" => json!({ "tools": [] }),
        "ping" => json!({}),
        _ => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "spyc serves only the agents it launches" },
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// `msg` with this proxy's `pane_id` and `cwd` under `params._meta` when it is
/// an `initialize` request, so the server can bind the connection to its pane,
/// or with no pane to the project holding its cwd (#99). Anything else, or
/// neither, passes through untouched.
pub(super) fn annotate_initialize<'a>(
    msg: &'a str,
    pane_id: Option<&str>,
    cwd: Option<&Path>,
) -> Cow<'a, str> {
    let pane_id = pane_id.filter(|p| !p.is_empty());
    let cwd = cwd.and_then(Path::to_str).filter(|c| !c.is_empty());
    if pane_id.is_none() && cwd.is_none() {
        return Cow::Borrowed(msg);
    }
    let Ok(mut request) = serde_json::from_str::<Value>(msg) else {
        return Cow::Borrowed(msg);
    };
    if request["method"] != "initialize" || request.get("id").is_none() {
        return Cow::Borrowed(msg);
    }
    let meta = request
        .as_object_mut()
        .map(|r| r.entry("params").or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut)
        .map(|p| p.entry("_meta").or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut);
    let Some(meta) = meta else {
        return Cow::Borrowed(msg);
    };
    if let Some(pane_id) = pane_id {
        meta.insert(PANE_ID_META.into(), Value::String(pane_id.into()));
    }
    if let Some(cwd) = cwd {
        meta.insert(CWD_META.into(), Value::String(cwd.into()));
    }
    Cow::Owned(request.to_string())
}

/// Proxy stdin/stdout ↔ the Unix socket `start` gives, naming `pane_id` and
/// `cwd` in the `initialize` it forwards. Messages use Content-Length framing
/// on the socket's side.
pub(super) fn run_proxy(
    start: Start<'_>,
    pane_id: Option<&str>,
    cwd: Option<&Path>,
    jar: Option<&Path>,
) -> anyhow::Result<()> {
    proxy_from(
        io::BufReader::new(agent_input()),
        io::stdout().lock(),
        start,
        (pane_id, cwd, jar),
        PROXY_IO_TIMEOUT,
    )
}

/// What the agent says, on standard input. From a socket it waits in no read,
/// which on macOS can miss the agent shutting its side. A pipe or a FIFO only
/// closes, which a read hears, and macOS's `poll` never says the end of a FIFO.
fn agent_input() -> Box<dyn io::Read + Send> {
    use rustix::fs::{FileType, fstat};
    let stdin = io::stdin();
    let socket = fstat(&stdin).is_ok_and(|s| FileType::from_raw_mode(s.st_mode).is_socket());
    if socket {
        Box::new(AwaitedIdle(stdin))
    } else {
        Box::new(stdin)
    }
}

/// [`run_proxy`] over any agent-side reader and writer, naming `pane_id` and
/// `cwd` in the `initialize` it forwards, and waiting at least `io_timeout` on
/// the server ([`PROXY_IO_TIMEOUT`] outside tests), with no jar to follow.
#[cfg(test)]
pub(super) fn proxy_io(
    stdin_reader: impl BufRead + Send + 'static,
    stdout_writer: impl Write,
    stream: UnixStream,
    pane_id: Option<&str>,
    cwd: Option<&Path>,
    io_timeout: std::time::Duration,
) -> anyhow::Result<()> {
    proxy_following(
        stdin_reader,
        stdout_writer,
        stream,
        (pane_id, cwd, None),
        io_timeout,
    )
}

// ── Unix socket server (background thread) ──────────────────────

/// Turn a failed MCP socket bind into a helpful error. A permission-denied
/// bind (EACCES / EPERM) almost always means a restricted sandbox refused the
/// bind — not a real misconfiguration — so point the user at rerunning under
/// normal permissions instead of leaving them with a bare "Operation not
/// permitted". Other errors get plain path context.
pub(super) fn socket_bind_error(err: std::io::Error, sock: &Path) -> anyhow::Error {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        anyhow::anyhow!(
            "MCP socket bind denied at {} ({err}) — this usually means a restricted \
             sandbox; rerun under normal permissions",
            sock.display()
        )
    } else {
        anyhow::Error::new(err).context(format!("binding MCP socket at {}", sock.display()))
    }
}

#[cfg(test)]
thread_local! {
    /// What happens as the next socket this thread binds has just been bound.
    pub(super) static AS_BOUND: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn as_bound() {
    if let Some(step) = AS_BOUND.take() {
        step();
    }
}

/// Bind the MCP socket at `sock`, in a directory `state::private::make_dir` has
/// made and checked, `0600`.
///
/// The umask stays as it is: it is the whole process's, so a narrower one would
/// narrow the files that other threads make meanwhile (#2886). The socket has
/// that umask's mode for a moment, and no other user reaches it then: its
/// directory is this user's and `0700`, and a connect needs to enter it. Nor is
/// a connection served until this has returned, or ever one of another user's
/// ([`handle_connection_of`]).
fn bind_owners_alone(sock: &Path) -> io::Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    // Through the state directory's held handle where the system can name it
    // (`state::private::held_path`).
    let at = crate::state::private::held_path(sock);
    let listener = UnixListener::bind(&at)?;
    #[cfg(test)]
    as_bound();
    // Nobody listens once this has failed, and a socket of a spyc that runs
    // reads as a busy one's (`mcp-socket-gone-on-evidence`).
    std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600)).inspect_err(|_| {
        let _ = crate::state::private::remove(sock);
    })?;
    Ok(listener)
}

/// Start the MCP server on a Unix domain socket. The socket path is
/// `~/.local/state/spyc/mcp-<PID>.sock`. The server runs on a
/// background thread and reads context from `ctx_path`. `cmd_tx` is the
/// write end of the command channel — writable actions go through it to
/// the main event loop.
pub fn start_socket_server(
    ctx_path: PathBuf,
    root: &Path,
    cmd_tx: std::sync::mpsc::Sender<McpRequest>,
) -> anyhow::Result<()> {
    // Refuse rather than fall back: the pre-unification code bound into a
    // world-readable bare `/tmp`, where a predictable socket name invites
    // squatting. No MCP beats MCP on a path we don't trust.
    let Some(sock) = socket_path() else {
        mcp_log("socket: no state directory ($XDG_STATE_HOME / $HOME unset) — not serving");
        anyhow::bail!("no state directory ($XDG_STATE_HOME / $HOME unset) — MCP server disabled");
    };

    // The state directory, made private.
    if let Some(parent) = sock.parent() {
        crate::state::private::make_dir(parent)?;
    }

    // Remove stale socket from a previous run.
    let _ = crate::state::private::remove(&sock);

    let listener = bind_owners_alone(&sock).map_err(|e| socket_bind_error(e, &sock))?;

    // Record the directory this spyc is rooted at, next to the socket, for
    // stdio discovery. Done before any connection is served.
    if let Some(dir) = state_dir() {
        write_root_marker(&dir, &[root]);
        super::let_go::make_token(&dir);
    }

    let ctx_path = Arc::new(ctx_path);
    let cmd_tx = Arc::new(cmd_tx);

    mcp_log(&format!("socket: listening on {}", sock.display()));

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    // A *persistent* accept error — classically EMFILE/ENFILE
                    // (the process or system fd table is full) — would spin
                    // this loop at 100% CPU: `incoming()` yields the same
                    // error immediately on every iteration. Back off briefly
                    // so the descriptor pressure can ease, then retry instead
                    // of busy-looping. Transient errors cost only one sleep.
                    mcp_log(&format!("socket: accept error: {e}"));
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    continue;
                }
            };
            mcp_log("socket: accepted connection");
            let ctx = Arc::clone(&ctx_path);
            let tx = Arc::clone(&cmd_tx);
            std::thread::spawn(move || {
                if let Err(e) = handle_socket_connection(stream, &ctx, &tx) {
                    mcp_log(&format!("socket: connection error: {e}"));
                }
            });
        }
    });

    Ok(())
}

/// Clean up the socket file and trusted-root sidecar on shutdown. A spyc
/// leaving for an upgrade in place first says it restarts, so none finds its
/// socket gone with nothing to say why (#2273).
pub fn cleanup_socket() {
    if super::behind::leaving()
        && let Some(dir) = state_dir()
    {
        super::behind::mark_in(&dir, std::process::id());
    }
    if let Some(sock) = socket_path() {
        let _ = crate::state::private::remove(&sock);
    }
    if let Some(dir) = state_dir() {
        let _ = crate::state::private::remove(&root_marker_path_in(&dir, std::process::id()));
        super::let_go::forget_token(&dir);
    }
}

/// Handle a single Unix socket connection. Uses the same Content-Length
/// framing as the stdio transport.
pub(super) fn handle_socket_connection(
    stream: UnixStream,
    ctx_path: &Path,
    cmd_tx: &std::sync::mpsc::Sender<McpRequest>,
) -> io::Result<()> {
    let me = rustix::process::geteuid().as_raw();
    handle_connection_of(me, stream, ctx_path, cmd_tx)
}

/// [`handle_socket_connection`] for a peer of user `uid` only (#74): another
/// user's process, or one the kernel can't name, is refused before a byte of
/// it is read. The socket's `0600` mode is the first fence.
pub(super) fn handle_connection_of(
    uid: u32,
    stream: UnixStream,
    ctx_path: &Path,
    cmd_tx: &std::sync::mpsc::Sender<McpRequest>,
) -> io::Result<()> {
    if !spyc_jar::jar::peer_is(&stream, uid) {
        mcp_log("socket: refused a connection from another user");
        return Ok(());
    }
    // Waiting in no read, which can miss the agent's end on macOS.
    let mut reader = io::BufReader::new(AwaitedIdle(stream.try_clone()?));
    // Bound writes so a stalled client (proxy) can't wedge this server thread
    // indefinitely. The reader intentionally has no timeout — the loop waits
    // for the next request, which is idle for minutes between agent calls.
    let _ = stream.set_write_timeout(Some(PROXY_IO_TIMEOUT));
    let number = NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed);
    let socket = stream.try_clone().ok();
    let line = Line::new(stream);
    let mut caller = Caller::connection(number, socket, Arc::clone(&line));
    let served = serve_connection(&mut reader, &line, ctx_path, cmd_tx, &mut caller);
    line.end_waits(caller.moved() || caller.refused(), cmd_tx);
    caller.close(cmd_tx);
    served
}

/// Numbers each accepted connection for `:activity dump`.
static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

/// [`handle_socket_connection`]'s read-dispatch loop, until the client closes.
/// It reads on while calls wait in the loop (`super::parked`).
fn serve_connection(
    reader: &mut impl BufRead,
    line: &Line,
    ctx_path: &Path,
    cmd_tx: &std::sync::mpsc::Sender<McpRequest>,
    caller: &mut Caller,
) -> io::Result<()> {
    loop {
        let msg = match read_lsp_message(reader) {
            Ok(msg) => msg,
            Err(e) => {
                if e.kind() == io::ErrorKind::UnexpectedEof {
                    break; // Connection closed.
                }
                // A message we couldn't frame/parse. Don't drop it silently —
                // log it AND surface a status-line warning to the TUI, then
                // close the connection (the client reconnects). Silent drops
                // hid the bare-newline report-status framing bug for days.
                mcp_log(&format!("socket: dropping malformed message: {e}"));
                let (reply_tx, _) = std::sync::mpsc::channel();
                let _ = cmd_tx.send(McpRequest {
                    command: McpCommand::MalformedSocketMessage {
                        detail: e.to_string(),
                    },
                    reply: reply_tx,
                    project: None,
                    pane_id: None,
                    conn: None,
                });
                break;
            }
        };
        // Before a moved pane's connection closes: its cancelled call gets no
        // answer either.
        line.hear_cancel(&msg, cmd_tx);
        if caller.moved() || super::moved::initialize_names_moved(&msg) {
            mcp_log(if caller.moved() {
                "socket: its pane moved to another spyc; answered \"not run\" and closed"
            } else {
                "socket: refused an initialize for a pane that moved to another spyc; answered \"not run\" and closed"
            });
            let answered = super::moved::answer_not_run(&mut line.writer(), &msg);
            if let Err(e) = answered {
                mcp_log(&format!(
                    "socket: the \"not run\" answer wasn't written: {e}"
                ));
            }
            break;
        }
        dispatch_for(&mut line.writer(), &msg, ctx_path, Some(cmd_tx), caller)?;
        if caller.refused() {
            // Its pane left as the loop bound its `initialize`, or as this
            // message was read.
            break;
        }
    }
    Ok(())
}

// ── Protocol handlers ────────────────────────────────────────────
