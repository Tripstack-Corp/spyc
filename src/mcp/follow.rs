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

/// The pane's jar, as its proxy follows it, and what the client rule has the
/// proxy keep (SPYC-TRAP `jar-client-rule`): the critical kind a connection
/// to the jar met that the proxy doesn't know, until the jar answers a lookup
/// again, and whether that was logged in the proxy's session.
pub(super) struct PaneJar<'a> {
    socket: &'a Path,
    met: Option<spyc_jar::client::UnknownKind>,
    said: bool,
}

impl<'a> PaneJar<'a> {
    pub(super) const fn new(socket: &'a Path) -> Self {
        Self {
            socket,
            met: None,
            said: false,
        }
    }

    // SPYC-TRAP(mcp-follows-jar): an agent finds spyc through its pane's jar
    // after the spyc that launched it goes; a proxy that ends with its first
    // spyc leaves the agent without spyc's tools, and nothing says so.
    /// The spyc that owns the jar now, connected and bound by replaying
    /// `binding`; asked until `until`. Once a connection to the jar met a
    /// critical kind the proxy doesn't know, the jar is asked no more on a
    /// timer, and only for a request the proxy can't serve without it
    /// (`needed`), once; the kind is logged the first time.
    pub(super) fn follow(
        &mut self,
        binding: &[String],
        io_timeout: Duration,
        until: Instant,
        needed: bool,
    ) -> Option<Upstream> {
        if self.met.is_some() && !needed {
            return None;
        }
        let once = self.met.is_some();
        loop {
            match crate::pane::jar::owner_mcp_answered(self.socket) {
                Ok(owner) => {
                    self.met = None;
                    if let Some(upstream) = owner
                        .and_then(|path| UnixStream::connect(&path).ok())
                        .and_then(|stream| Upstream::new(stream, io_timeout).ok())
                        .and_then(|up| bind(up, binding, io_timeout))
                    {
                        mcp_log("proxy: following the pane's jar to the spyc that owns it now");
                        return Some(upstream);
                    }
                }
                Err(e) => {
                    if let Some(met) = spyc_jar::client::met_in(&e) {
                        self.met = Some(met);
                        if !std::mem::replace(&mut self.said, true) {
                            mcp_log(&format!(
                                "proxy: the pane's jar closed its connection: {met}"
                            ));
                        }
                        return None;
                    }
                }
            }
            if once {
                return None;
            }
            if Instant::now() >= until {
                mcp_log("proxy: the pane's jar names no spyc that answers");
                return None;
            }
            std::thread::sleep(FOLLOW_POLL);
        }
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
    use spyc_jar::proto::{self, CRITICAL, Msg};
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// A jar's kind version 1 doesn't know, in the range kept for kinds no
    /// release knows.
    const LATER_JAR_KIND: u8 = 251;
    /// What a later version appends to a fixed payload.
    const LATER: &[u8] = b"\x00\x03\x01later-field";
    /// How long the fake waits for a client gone quiet before it goes back to
    /// its accept, and for the client's close after its answer: the fake's
    /// pace, never a verdict.
    const WAIT: Duration = Duration::from_secs(5);
    /// The pause between a test's looks at what it waits for.
    const LOOK_AGAIN: Duration = Duration::from_millis(20);

    fn frame(kind: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
        let len = u32::try_from(payload.len() + 2).expect("a small frame");
        let mut f = len.to_be_bytes().to_vec();
        f.extend([kind, flags]);
        f.extend(payload);
        f
    }

    /// `msg` with what a later version might add after its last field.
    fn grown(msg: &Msg) -> Vec<u8> {
        let mut f = proto::encode(msg);
        f.extend(LATER);
        let len = u32::try_from(f.len() - 4).expect("a small frame");
        f[..4].copy_from_slice(&len.to_be_bytes());
        f
    }

    /// A later jar's `welcome`: an ancillary frame of a kind version 1
    /// doesn't know before it and after it, and its payload grown at its end.
    fn later_welcome(conn: &mut UnixStream, pid: u32) {
        conn.write_all(&frame(LATER_JAR_KIND, 0, b"before the welcome"))
            .expect("an ancillary frame");
        conn.write_all(&grown(&Msg::Welcome {
            version: 1,
            child_pid: pid,
            head: 0,
            base: 0,
            rows: 24,
            cols: 80,
        }))
        .expect("the welcome");
        conn.write_all(&frame(LATER_JAR_KIND, 0, b"after the welcome"))
            .expect("an ancillary frame");
    }

    /// A fake jar from [`later_lookup`], which ends with its test. Dropped,
    /// it stops the fake's accept, wakes it with one connection and takes its
    /// socket away, so nothing reaches the fake after its test. A test
    /// declares it after its directory, so it goes first, unwinding too. It
    /// counts the lookups that came, and those whose client closed its
    /// connection after the answer was sent.
    struct LaterLookup {
        socket: PathBuf,
        stop: Arc<AtomicBool>,
        lookups: Arc<AtomicUsize>,
        closed: Arc<AtomicUsize>,
    }

    impl Drop for LaterLookup {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = UnixStream::connect(&self.socket);
            let _ = std::fs::remove_file(&self.socket);
        }
    }

    /// A later jar that answers a lookup: its welcome as [`later_welcome`], an
    /// ancillary frame, then `before` (raw), then `fields`.
    fn later_lookup(dir: &Path, before: Vec<u8>, fields: Vec<(String, String)>) -> LaterLookup {
        // A directory of this user's alone, in another (`dir`), as `owner_mcp`
        // asks of a jar's socket (`place::trusted`).
        let jars = dir.join("jars");
        std::fs::create_dir(&jars).expect("the fake jar's directory");
        for private in [dir, &jars] {
            std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700))
                .expect("the fake jar's directories, private");
        }
        let socket = jars.join("later.sock");
        let listener = UnixListener::bind(&socket).expect("bind the fake jar's socket");
        let stop = Arc::new(AtomicBool::new(false));
        let lookups = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        let (stopped, counted, ended) =
            (Arc::clone(&stop), Arc::clone(&lookups), Arc::clone(&closed));
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(mut conn) = conn else {
                    return;
                };
                // A client gone quiet doesn't keep the fake from its accept.
                let _ = conn.set_read_timeout(Some(WAIT));
                if !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Hello { .. }))) {
                    continue;
                }
                later_welcome(&mut conn, 0);
                if !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe))) {
                    continue;
                }
                counted.fetch_add(1, Ordering::SeqCst);
                let _ = conn.write_all(&frame(LATER_JAR_KIND, 0, b"a later notice"));
                let _ = conn.write_all(&before);
                let _ = proto::write_msg(
                    &mut conn,
                    &Msg::Description {
                        fields: fields.clone(),
                    },
                );
                // The client's close: its end, or, on Linux, a reset when it
                // closed with the answer unread.
                let mut rest = [0u8; 64];
                let closed = match std::io::Read::read(&mut conn, &mut rest) {
                    Ok(n) => n == 0,
                    Err(e) => e.kind() == std::io::ErrorKind::ConnectionReset,
                };
                if closed {
                    ended.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        LaterLookup {
            socket,
            stop,
            lookups,
            closed,
        }
    }

    fn later_fields(mcp: &Path) -> Vec<(String, String)> {
        vec![
            ("pid".into(), "4242".into()),
            ("listening".into(), "tcp 127.0.0.1:8080".into()),
            ("owner_mcp".into(), mcp.display().to_string()),
        ]
    }

    /// A critical kind the proxy's lookup doesn't know, before the jar's
    /// answer (#1797). Under the client rule the lookup closes its
    /// connection and the proxy says which kind it met, in its log, once for
    /// its session, not "names no spyc that answers"; and it doesn't come
    /// back on its own: a proxy whose spyc went asks its jar only for a
    /// request it can't serve otherwise, once per such request, never on a
    /// timer and never for a notification. Each request still gets its
    /// answer, and the lookup never hangs.
    #[test]
    fn the_mcp_proxys_lookup_meeting_an_unknown_critical_kind_closes_names_it_and_asks_once() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = PathBuf::from("/tmp/spyc-later/mcp.sock");
        let critical = frame(LATER_JAR_KIND, CRITICAL, b"a later order");
        let jar = later_lookup(dir.path(), critical, later_fields(&mcp));
        // The stand-in spyc goes once the proxy's first request reaches it,
        // as a spyc that goes mid-run does: the proxy has set up its first
        // connection, and meets the end in its exchange. macOS refuses a
        // timeout on a socket whose peer has already closed.
        let (gone, server_side) = UnixStream::pair().unwrap();
        let stand_in =
            std::thread::spawn(move || read_lsp_message(&mut BufReader::new(server_side)).is_ok());
        let stdin = [
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        ]
        .map(|m| format!("{m}\n"))
        .concat();
        let mut stdout = Vec::new();
        crate::state::with_state_root(dir.path(), || {
            super::super::server::proxy_following(
                std::io::Cursor::new(stdin),
                &mut stdout,
                gone,
                (None, None, Some(&jar.socket)),
                Duration::from_secs(1),
            )
        })
        .unwrap();
        // The proxy has ended, and its end of the pair with it.
        let reached = stand_in.join().expect("the stand-in spyc ends");
        assert!(
            reached,
            "premise: the proxy's first request reached the stand-in spyc"
        );
        let log = std::fs::read_to_string(dir.path().join("mcp.log")).unwrap_or_default();
        let named = format!("kind {LATER_JAR_KIND}");
        assert_eq!(
            log.matches(&named).count(),
            1,
            "the log names the kind other than once: {log}"
        );
        assert!(
            !log.contains("names no spyc that answers"),
            "the log names the wrong cause: {log}"
        );
        let asked = jar.lookups.load(Ordering::SeqCst);
        assert_eq!(
            asked, 2,
            "the proxy asked its jar other than once for each request; it logged: {log}"
        );
        let replies = String::from_utf8_lossy(&stdout);
        for id in [r#""id":1"#, r#""id":2"#] {
            assert!(replies.contains(id), "no answer for {id}: {replies}");
        }
        let mut patience = crate::patience::Patience::new("the proxy's lookups to close");
        while jar.closed.load(Ordering::SeqCst) < asked {
            patience.tick(|| {
                format!(
                    "{} of {asked} lookups closed by the proxy",
                    jar.closed.load(Ordering::SeqCst)
                )
            });
            std::thread::sleep(LOOK_AGAIN);
        }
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
