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

use super::deadline::{Budgets, proxy_wait_by};
use super::framing::{read_lsp_message, send_message};
use super::mcp_log;

/// How often a proxy whose spyc has gone asks its jar for the next one.
const FOLLOW_POLL: Duration = Duration::from_millis(250);

/// The proxy's connection to a spyc.
pub(super) struct Upstream {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    /// The reply budgets that spyc stated in its answer to `initialize`.
    stated: Option<Budgets>,
}

/// What a message read from a spyc is to the request it was read for.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Read {
    /// Its reply.
    Reply,
    /// Something the spyc sent unasked (a notification, or a request of its
    /// own), for the agent.
    Unasked,
    /// A reply to another request.
    Stale,
}

/// What `msg`, read from a spyc, is to a request whose `id` was sent (`None`
/// for one that didn't parse, whose reply is whatever comes next).
pub(super) fn read_for(msg: &str, id: Option<&Value>) -> Read {
    let Ok(msg) = serde_json::from_str::<Value>(msg) else {
        return Read::Reply;
    };
    if msg.get("method").is_some() {
        Read::Unasked
    } else if id.is_none_or(|id| msg.get("id") == Some(id)) {
        Read::Reply
    } else {
        Read::Stale
    }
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
            stated: None,
        })
    }

    /// How long to wait for the answer to `request`: past this build's
    /// budget for it and the one this spyc stated, and never less than `floor`.
    pub(super) fn wait_for(&self, request: &Value, floor: Duration) -> Duration {
        proxy_wait_by(request, floor, self.stated.as_ref())
    }

    /// Send `msg`, and for a request, read its reply within `wait`. What the
    /// spyc sends unasked meanwhile goes to `unasked`, in order, and a reply
    /// to another request is dropped, so each reply goes to its own request.
    pub(super) fn exchange(
        &mut self,
        msg: &str,
        is_request: bool,
        wait: Duration,
        unasked: &mut Vec<String>,
    ) -> Result<Option<String>, Failure> {
        send_message(&mut self.writer, msg).map_err(Failure::Gone)?;
        if !is_request {
            return Ok(None);
        }
        let sent = serde_json::from_str::<Value>(msg).ok();
        let id = sent.as_ref().and_then(|s| s.get("id"));
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Failure::Silent(io::ErrorKind::TimedOut.into()));
            }
            let _ = self.reader.get_ref().set_read_timeout(Some(left));
            let read = match read_lsp_message(&mut self.reader) {
                Ok(read) => read,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Err(Failure::Silent(e));
                }
                Err(e) => return Err(Failure::Gone(e)),
            };
            match read_for(&read, id) {
                Read::Reply => {
                    if sent.as_ref().is_some_and(|s| s["method"] == "initialize") {
                        self.stated = serde_json::from_str(&read)
                            .ok()
                            .and_then(|r| Budgets::stated_in(&r));
                    }
                    return Ok(Some(read));
                }
                Read::Unasked => unasked.push(read),
                Read::Stale => mcp_log("proxy: dropped a reply to another request"),
            }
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
/// `binding`; asked until `until`.
pub(super) fn follow(
    jar: &Path,
    binding: &[String],
    io_timeout: Duration,
    until: Instant,
) -> Option<Upstream> {
    loop {
        if let Some(upstream) = crate::pane::jar::owner_mcp(jar)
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

/// Replay `binding` on `up`, its replies, and anything sent unasked meanwhile,
/// read and dropped. The reply to `initialize` states that spyc's budgets.
fn bind(mut up: Upstream, binding: &[String], io_timeout: Duration) -> Option<Upstream> {
    for msg in binding {
        let is_request = serde_json::from_str::<Value>(msg).is_ok_and(|v| v.get("id").is_some());
        up.exchange(msg, is_request, io_timeout, &mut Vec::new())
            .ok()?;
    }
    Some(up)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_is_its_requests_reply_unasked_or_stale() {
        let id = serde_json::json!(4);
        let read = |msg: Value| read_for(&msg.to_string(), Some(&id));
        assert_eq!(
            read(serde_json::json!({"id": 4, "result": {}})),
            Read::Reply
        );
        assert_eq!(read(serde_json::json!({"id": 4, "error": {}})), Read::Reply);
        assert_eq!(
            read(serde_json::json!({"id": 3, "result": {}})),
            Read::Stale
        );
        assert_eq!(
            read(serde_json::json!({"method": "notifications/tools/list_changed"})),
            Read::Unasked
        );
        assert_eq!(
            read(serde_json::json!({"id": 4, "method": "sampling/createMessage"})),
            Read::Unasked
        );
        assert_eq!(read_for("not json", Some(&id)), Read::Reply);
        assert_eq!(read_for(r#"{"id": 9, "result": {}}"#, None), Read::Reply);
    }

    /// A proxy that follows its jar to another spyc waits by that spyc's
    /// budgets, stated in its answer to the replayed `initialize`.
    #[test]
    fn a_replayed_initialize_takes_the_new_spycs_budgets() {
        let (proxy_side, server_side) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let mut writer = server_side.try_clone().unwrap();
            let mut reader = BufReader::new(server_side);
            let init: Value =
                serde_json::from_str(&read_lsp_message(&mut reader).unwrap()).unwrap();
            let reply = serde_json::json!({"jsonrpc": "2.0", "id": init["id"], "result": {
                "_meta": {super::super::deadline::BUDGETS_META: {"defaultMs": 600_000}}}});
            send_message(
                &mut writer,
                &serde_json::json!({"method": "notifications/message"}).to_string(),
            )
            .unwrap();
            send_message(&mut writer, &reply.to_string()).unwrap();
            // An `initialized` notification, read so the proxy's write lands.
            let _ = read_lsp_message(&mut reader);
        });
        let binding = [
            serde_json::json!({"jsonrpc": "2.0", "id": 0, "method": "initialize"}).to_string(),
            serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
                .to_string(),
        ];
        let up = Upstream::new(proxy_side, Duration::from_secs(5)).unwrap();
        let up = bind(up, &binding, Duration::from_secs(5)).expect("bound");
        let call = serde_json::json!({"method": "tools/call", "params": {"name": "any"}});
        assert!(
            up.wait_for(&call, Duration::ZERO) >= Duration::from_secs(600),
            "{:?}",
            up.wait_for(&call, Duration::ZERO)
        );
        server.join().unwrap();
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
