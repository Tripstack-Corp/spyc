//! An agent's MCP proxy follows its pane's jar (R30a). The proxy reaches the
//! spyc that launched the agent; when that spyc goes (a crash, the handover
//! `^d` makes, an upgrade), the agent's tab runs on in its jar, which a new
//! spyc takes back. The proxy then asks the jar, named by `SPYC_JAR_SOCKET`,
//! where its owner's MCP socket is now, connects there, and replays the
//! `initialize` and `initialized` it began with, so the new spyc knows the
//! pane. While no spyc owns the jar, a request waits for one within its own
//! wait, then gets an error, and the proxy carries on for the next.

use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::framing::{read_lsp_message, send_message};
use super::mcp_log;

/// How often a proxy whose spyc has gone asks its jar for the next one.
const FOLLOW_POLL: Duration = Duration::from_millis(250);

/// The proxy's connection to a spyc.
pub(super) struct Upstream {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

/// Why an exchange with a spyc failed.
pub(super) enum Failure {
    /// The spyc went: the connection ended or broke.
    Gone(io::Error),
    /// The spyc is there and didn't answer within the wait.
    Silent(io::Error),
}

impl Upstream {
    pub(super) fn new(stream: UnixStream, io_timeout: Duration) -> io::Result<Self> {
        let reader = stream.try_clone()?;
        // Bound socket IO so a wedged server can't hang the agent; each
        // request's read is bounded again by what the server may take over it.
        reader.set_read_timeout(Some(io_timeout))?;
        stream.set_write_timeout(Some(io_timeout))?;
        Ok(Self {
            reader: BufReader::new(reader),
            writer: stream,
        })
    }

    /// Send `msg`, and for a request, read its reply within `wait`.
    pub(super) fn exchange(
        &mut self,
        msg: &str,
        is_request: bool,
        wait: Duration,
    ) -> Result<Option<String>, Failure> {
        send_message(&mut self.writer, msg).map_err(Failure::Gone)?;
        if !is_request {
            return Ok(None);
        }
        let _ = self.reader.get_ref().set_read_timeout(Some(wait));
        match read_lsp_message(&mut self.reader) {
            Ok(reply) => Ok(Some(reply)),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Err(Failure::Silent(e))
            }
            Err(e) => Err(Failure::Gone(e)),
        }
    }
}

/// Whether `msg` binds a session to its pane, to be replayed to the next spyc.
pub(super) fn binds(msg: &Value) -> bool {
    matches!(
        msg["method"].as_str(),
        Some("initialize" | "notifications/initialized")
    )
}

// SPYC-TRAP(mcp-follows-jar): an agent finds spyc through its pane's jar
// after the spyc that launched it goes; a proxy that ends with its first spyc
// leaves the agent without spyc's tools, and nothing says so.
/// The spyc that owns the jar at `jar` now, connected and bound by replaying
/// `binding`; asked until `until`. A jar that sends a critical kind this
/// build doesn't know isn't asked again for this request: the agent's next
/// request asks once more.
pub(super) fn follow(
    jar: &Path,
    binding: &[String],
    io_timeout: Duration,
    until: Instant,
) -> Option<Upstream> {
    loop {
        let asked = crate::pane::jar::owner_mcp(jar);
        if let Some(kind) = asked.as_ref().err().and_then(unknown_kind) {
            mcp_log(&format!(
                "proxy: the pane's jar sent a critical frame of kind {kind}, which this spyc \
                 doesn't know; asking it no more for this request"
            ));
            return None;
        }
        if let Some(upstream) = asked
            .ok()
            .flatten()
            .and_then(|path| UnixStream::connect(&path).ok())
            .and_then(|stream| Upstream::new(stream, io_timeout).ok())
            .and_then(|up| bind(up, binding, io_timeout))
        {
            mcp_log("proxy: following the pane's jar to the spyc that owns it now");
            return Some(upstream);
        }
        if Instant::now() >= until {
            mcp_log("proxy: the pane's jar names no spyc that answers");
            return None;
        }
        std::thread::sleep(FOLLOW_POLL);
    }
}

/// The critical kind this build doesn't know that `e` met, when that is what
/// `e` is.
fn unknown_kind(e: &anyhow::Error) -> Option<u8> {
    match e.downcast_ref::<spyc_jar::proto::ReadError>() {
        Some(spyc_jar::proto::ReadError::UnknownCritical(kind)) => Some(*kind),
        _ => None,
    }
}

/// Replay `binding` on `up`, its replies read and dropped.
fn bind(mut up: Upstream, binding: &[String], io_timeout: Duration) -> Option<Upstream> {
    for msg in binding {
        let is_request = serde_json::from_str::<Value>(msg).is_ok_and(|v| v.get("id").is_some());
        up.exchange(msg, is_request, io_timeout).ok()?;
    }
    Some(up)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A kind no version-1 jar sends, in the range kept for kinds no release
    /// knows.
    const LATER_KIND: u8 = 250;

    /// A later jar in a directory that is this user's alone: it welcomes each
    /// lookup and answers its `describe` with a critical frame of
    /// [`LATER_KIND`]. How many lookups came.
    fn later_jar(dir: &Path) -> (std::path::PathBuf, Arc<AtomicUsize>) {
        use spyc_jar::proto::{self, CRITICAL, Msg};
        use std::os::unix::fs::PermissionsExt;
        let jars = dir.join("jars");
        std::fs::create_dir(&jars).unwrap();
        std::fs::set_permissions(&jars, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = jars.join("j.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        std::thread::spawn(move || {
            for mut conn in listener.incoming().flatten() {
                count.fetch_add(1, Ordering::SeqCst);
                let welcome = Msg::Welcome {
                    version: 1,
                    child_pid: 4242,
                    head: 0,
                    base: 0,
                    rows: 24,
                    cols: 80,
                };
                let _ = proto::read_msg(&mut conn);
                let _ = proto::write_msg(&mut conn, &welcome);
                if matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe))) {
                    let mut frame = 2u32.to_be_bytes().to_vec();
                    frame.extend([LATER_KIND, CRITICAL]);
                    let _ = conn.write_all(&frame);
                }
            }
        });
        (socket, asked)
    }

    /// #1797: a proxy whose spyc went, asking its jar for the next one and
    /// meeting a critical kind it doesn't know, asks no more for that
    /// request, and logs the kind it met rather than a jar naming no spyc.
    #[test]
    fn a_jar_that_sends_an_unknown_critical_kind_is_asked_once_and_named() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let (socket, asked) = later_jar(dir.path());
        let (gone, server_side) = UnixStream::pair().unwrap();
        drop(server_side);
        let request = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let mut stdout = Vec::new();
        crate::state::with_state_root(dir.path(), || {
            super::super::server::proxy_following(
                std::io::Cursor::new(format!("{request}\n")),
                &mut stdout,
                gone,
                (None, None, Some(&socket)),
                Duration::from_secs(2),
            )
        })
        .unwrap();
        let log = std::fs::read_to_string(dir.path().join("mcp.log")).unwrap_or_default();
        assert!(
            log.contains(&format!("kind {LATER_KIND}")),
            "the log doesn't name the kind: {log}"
        );
        assert_eq!(
            asked.load(Ordering::SeqCst),
            1,
            "the proxy asked again after the jar sent a kind it doesn't know; it logged: {log}"
        );
        assert!(
            String::from_utf8_lossy(&stdout).contains(r#""id":1"#),
            "the request went unanswered"
        );
    }

    #[test]
    fn initialize_and_initialized_bind_a_session_and_nothing_else_does() {
        let msg = |m: &str| serde_json::json!({ "jsonrpc": "2.0", "method": m });
        assert!(binds(&msg("initialize")));
        assert!(binds(&msg("notifications/initialized")));
        assert!(!binds(&msg("tools/call")));
        assert!(!binds(&msg("notifications/cancelled")));
    }
}
