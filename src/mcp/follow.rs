//! An agent's MCP proxy follows its pane's jar (R30a). The proxy reaches the
//! spyc that launched the agent; when that spyc goes (a crash, the handover
//! `^d` makes, an upgrade), the agent's tab runs on in its jar, which a new
//! spyc takes back. The proxy then asks the jar, named by `SPYC_JAR_SOCKET`,
//! where its owner's MCP socket is now, connects there, and replays the
//! `initialize` and `initialized` it began with, so the new spyc knows the
//! pane, `initialize` asking for the protocol version its session negotiated.
//! While no spyc owns the jar, a request waits for one within its own wait,
//! then gets an error, and the proxy carries on for the next.
//!
//! A spyc the proxy reaches may be a later build: the proxy waits on the
//! reply budgets it published, and takes as a request's reply only a reply
//! with that request's id, passing what the spyc sends unasked to the agent.

use std::io::{self, BufReader};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::deadline::{Budgets, budgets_in};
use super::framing::{read_lsp_message, send_message};
use super::mcp_log;
use super::proxy::Event;

/// How often a proxy whose spyc has gone asks its jar for the next one.
const FOLLOW_POLL: Duration = Duration::from_millis(250);

/// The proxy's connection to a spyc.
pub(super) struct Upstream {
    /// The spyc's side, read here until [`Upstream::listen`] hands it to a
    /// thread of its own.
    reader: Option<BufReader<UnixStream>>,
    writer: UnixStream,
    /// What the thread [`Upstream::listen`] started writes to the spyc, in
    /// order.
    queue: Option<Sender<String>>,
    /// The reply budgets the spyc published in its answer to `initialize`.
    budgets: Option<Budgets>,
}

/// A message from the agent, as the proxy sends it to a spyc.
#[derive(Clone, Copy)]
pub(super) struct Outgoing<'a> {
    pub(super) text: &'a str,
    /// `text`, parsed; `None` when it isn't JSON.
    pub(super) parsed: Option<&'a Value>,
}

impl<'a> Outgoing<'a> {
    /// Whether it gets a reply: a message with an `id` and a `method`, or
    /// one that doesn't parse. One with an `id` and no `method` is the
    /// agent's answer to a request of the spyc's, which gets none.
    pub(super) fn is_request(self) -> bool {
        self.parsed
            .is_none_or(|v| v.get("id").is_some() && v.get("method").is_some())
    }

    fn id(self) -> Option<&'a Value> {
        self.parsed.and_then(|v| v.get("id"))
    }

    fn is_initialize(self) -> bool {
        self.parsed.is_some_and(|v| v["method"] == "initialize")
    }
}

/// What a message from the spyc is to the request the proxy waits on.
enum Heard {
    /// Its reply: one with no `method`, the request's `id` or a null one,
    /// or one that doesn't parse.
    Reply,
    /// Something the spyc sent unasked, a notification or a request of its
    /// own: it has a `method`.
    Unasked,
    /// A reply to another id, which nothing waits on.
    Stale,
}

fn heard(msg: &str, asked: Option<&Value>) -> Heard {
    let Ok(msg) = serde_json::from_str::<Value>(msg) else {
        return Heard::Reply;
    };
    if msg.get("method").is_some() {
        return Heard::Unasked;
    }
    match (asked, msg.get("id")) {
        (Some(asked), Some(id)) if id != asked && !id.is_null() => Heard::Stale,
        _ => Heard::Reply,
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
            reader: Some(BufReader::new(reader)),
            writer: stream,
            queue: None,
            budgets: None,
        })
    }

    /// Read what the spyc sends from now on on a thread of its own, each
    /// message an [`Event::Spyc`] of connection `conn` on `tx`, its end an
    /// [`Event::SpycGone`]; and write what [`Self::send`] is given on another
    /// ([`write_spyc`]). Dropping the connection ends both threads.
    pub(super) fn listen(&mut self, conn: u64, tx: Sender<Event>) {
        match self.writer.try_clone() {
            Ok(writer) => self.queue = Some(write_spyc(writer)),
            Err(e) => mcp_log(&format!(
                "proxy: no writer thread, so writes wait in turn: {e}"
            )),
        }
        let Some(mut reader) = self.reader.take() else {
            return;
        };
        // The proxy's loop times each request's wait; this read waits on.
        let _ = reader.get_ref().set_read_timeout(None);
        std::thread::spawn(move || {
            loop {
                match read_lsp_message(&mut reader) {
                    Ok(msg) => {
                        if tx.send(Event::Spyc { conn, msg }).is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        let _ = tx.send(Event::SpycGone { conn, error });
                        return;
                    }
                }
            }
        });
    }

    /// Send `text` to the spyc: to the writer's thread once
    /// [`Self::listen`] has started it, which fails only once that thread
    /// has ended; before, written here.
    pub(super) fn send(&mut self, text: &str) -> io::Result<()> {
        match &self.queue {
            Some(queue) => queue
                .send(text.to_owned())
                .map_err(|_| io::ErrorKind::BrokenPipe.into()),
            None => send_message(&mut self.writer, text),
        }
    }

    /// Keep the reply budgets the spyc published in `reply`, its answer to
    /// `initialize`.
    pub(super) fn take_budgets(&mut self, reply: &str) {
        self.budgets = budgets_in(reply);
    }

    /// The reply budgets the spyc published; `None` before its answer to
    /// `initialize`, or when it published none.
    pub(super) const fn budgets(&self) -> Option<&Budgets> {
        self.budgets.as_ref()
    }

    /// Send `out`, and for a request, read its reply within `wait`, before
    /// [`Self::listen`]: a follow's replay. What the spyc sends unasked
    /// meanwhile goes on `unasked`, for the agent.
    pub(super) fn exchange(
        &mut self,
        out: Outgoing<'_>,
        wait: Duration,
        unasked: &mut Vec<String>,
    ) -> Result<Option<String>, Failure> {
        send_message(&mut self.writer, out.text).map_err(Failure::Gone)?;
        if !out.is_request() {
            return Ok(None);
        }
        let until = Instant::now() + wait;
        loop {
            let msg = self.read_until(until)?;
            match heard(&msg, out.id()) {
                Heard::Reply => {
                    if out.is_initialize() {
                        self.budgets = budgets_in(&msg);
                    }
                    return Ok(Some(msg));
                }
                Heard::Unasked => unasked.push(msg),
                Heard::Stale => mcp_log("proxy: dropped a reply to a request it isn't waiting on"),
            }
        }
    }

    /// The spyc's next message, read by `until`.
    fn read_until(&mut self, until: Instant) -> Result<String, Failure> {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Failure::Silent(io::ErrorKind::TimedOut.into()));
        }
        let Some(reader) = self.reader.as_mut() else {
            return Err(Failure::Gone(io::ErrorKind::NotConnected.into()));
        };
        let _ = reader.get_ref().set_read_timeout(Some(left));
        read_lsp_message(reader).map_err(|e| {
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) {
                Failure::Silent(e)
            } else {
                Failure::Gone(e)
            }
        })
    }
}

/// Write each message sent on the returned queue to the spyc at `writer`, in
/// order, on a thread of its own. A write waits as long as it takes: a spyc
/// busy with a call reads the next message only once the call ends, and a
/// write that waits is no sign it has gone. A write that fails shuts the
/// connection, so its reader's thread ends and says the spyc went.
fn write_spyc(mut writer: UnixStream) -> Sender<String> {
    let (queue, queued) = mpsc::channel::<String>();
    let _ = writer.set_write_timeout(None);
    std::thread::spawn(move || {
        for text in queued {
            if let Err(e) = send_message(&mut writer, &text) {
                mcp_log(&format!("proxy: a write to the spyc failed: {e}"));
                let _ = writer.shutdown(Shutdown::Both);
                return;
            }
        }
    });
    queue
}

impl Drop for Upstream {
    /// Shut the connection, so the threads [`Upstream::listen`] started,
    /// which read and write copies of it, end.
    fn drop(&mut self) {
        let _ = self.writer.shutdown(Shutdown::Both);
    }
}

/// Whether `msg` binds a session to its pane, to be replayed to the next spyc.
pub(super) fn binds(msg: &Value) -> bool {
    matches!(
        msg["method"].as_str(),
        Some("initialize" | "notifications/initialized")
    )
}

/// What a session sent to bind itself to its pane, replayed to the next spyc
/// when the proxy follows its jar, and the protocol version the first answer
/// to its `initialize` negotiated.
#[derive(Default)]
pub(super) struct Binding {
    /// The session's answered `initialize`, asking for the negotiated version.
    initialize: Option<String>,
    /// What else binds it: `notifications/initialized`.
    after: Vec<String>,
    negotiated: Option<String>,
}

impl Binding {
    /// Keep `msg`, a message the agent sent that gets no reply and `parsed`
    /// is, when it binds the session.
    pub(super) fn sent(&mut self, msg: &str, parsed: Option<&Value>) {
        if parsed.is_some_and(|p| binds(p) && p["method"] != "initialize") {
            self.after.push(msg.to_owned());
        }
    }

    /// Keep `initialize`, as the agent sent it, now `reply` answers it. It is
    /// kept asking for the version the session negotiated, which a later spyc
    /// must answer (ARCHITECTURE.md → "What a running proxy relies on from a
    /// later spyc"), rather than a newer one the agent asked for.
    pub(super) fn answered(&mut self, initialize: &str, reply: &str) {
        if self.negotiated.is_none() {
            self.negotiated = serde_json::from_str::<Value>(reply)
                .ok()
                .and_then(|r| r["result"]["protocolVersion"].as_str().map(str::to_owned));
        }
        let asking = serde_json::from_str::<Value>(initialize)
            .ok()
            .zip(self.negotiated.as_deref())
            .and_then(|(parsed, version)| asking_for(&parsed, version));
        self.initialize = Some(asking.unwrap_or_else(|| initialize.to_owned()));
    }

    /// What a follow replays, in order: `initialize`, then what came after
    /// it; nothing before an `initialize` was answered.
    fn replay(&self) -> impl Iterator<Item = &String> {
        let after = self.initialize.is_some().then_some(&self.after);
        self.initialize.iter().chain(after.into_iter().flatten())
    }
}

/// `initialize` asking for `version`; `None` when its `params` aren't an
/// object to put it in.
fn asking_for(initialize: &Value, version: &str) -> Option<String> {
    let mut initialize = initialize.clone();
    let request = initialize.as_object_mut()?;
    let params = request
        .entry("params")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    params
        .as_object_mut()?
        .insert("protocolVersion".into(), Value::String(version.into()));
    Some(initialize.to_string())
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
    /// `binding`; asked until `until`. What it sends unasked meanwhile goes
    /// on `unasked`. Once a connection to the jar met a critical kind the
    /// proxy doesn't know, the jar is asked no more on a timer, and only for a
    /// request the proxy can't serve without it (`needed`), once; the kind is
    /// logged the first time.
    pub(super) fn follow(
        &mut self,
        binding: &Binding,
        io_timeout: Duration,
        until: Instant,
        needed: bool,
        unasked: &mut Vec<String>,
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
                        .and_then(|path| super::reach(&path).ok())
                        .and_then(|stream| Upstream::new(stream, io_timeout).ok())
                        .and_then(|up| bind(up, binding, io_timeout, unasked))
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

/// Replay `binding` on `up`, its replies read and dropped, and what the
/// spyc sends unasked put on `unasked`.
fn bind(
    mut up: Upstream,
    binding: &Binding,
    io_timeout: Duration,
    unasked: &mut Vec<String>,
) -> Option<Upstream> {
    for msg in binding.replay() {
        let parsed = serde_json::from_str::<Value>(msg).ok();
        let out = Outgoing {
            text: msg,
            parsed: parsed.as_ref(),
        };
        let replayed = up.exchange(out, io_timeout, unasked);
        if let Err(Failure::Gone(e) | Failure::Silent(e)) = replayed {
            mcp_log(&format!(
                "proxy: the spyc it followed to didn't take the replay: {e}"
            ));
            return None;
        }
    }
    Some(up)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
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

    /// The key a stand-in spyc publishes its reply budgets under.
    const BUDGETS: &str = "io.github.tripstack-corp.spyc/replyBudgetsMs";
    /// A tool a later spyc offers that no build of the proxy knows.
    const LATER_TOOL: &str = "a_later_tool";
    /// How long the later spyc takes over [`LATER_TOOL`]: past the most a
    /// 3.0.0 proxy waits on its own for a tool it doesn't know (a loop
    /// command's 5 s and its 5 s margin), and past the first spyc's budget for
    /// it with that margin.
    const OUTLASTS: Duration = Duration::from_secs(12);

    /// A stand-in spyc's answer to `initialize`: the version it was asked
    /// for when it speaks it, else its newest, and `budgets`.
    fn initialized(asked: &Value, speaks: &[&str], budgets: &Value) -> Value {
        let version = asked["params"]["protocolVersion"]
            .as_str()
            .filter(|v| speaks.contains(v))
            .unwrap_or(speaks[0]);
        json!({"jsonrpc": "2.0", "id": asked["id"], "result": {
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "a stand-in spyc", "version": "0"},
            "_meta": {BUDGETS: budgets},
        }})
    }

    /// A stand-in spyc on `conn` that speaks `speaks`, newest first, and
    /// publishes `budgets`. It answers a call to [`LATER_TOOL`] after
    /// `slow`, and anything else at once; with `goes`, it goes at the first
    /// request after `initialize`, as a spyc that goes mid-run does. What it
    /// heard, in order.
    fn stand_in(
        conn: UnixStream,
        speaks: &'static [&'static str],
        budgets: Value,
        slow: Duration,
        goes: bool,
    ) -> Vec<Value> {
        let mut writer = conn.try_clone().expect("the stand-in's writer");
        let mut reader = BufReader::new(conn);
        let mut heard = Vec::new();
        while let Ok(msg) = read_lsp_message(&mut reader) {
            let msg: Value = serde_json::from_str(&msg).expect("the proxy sends JSON");
            heard.push(msg.clone());
            let Some(id) = msg.get("id") else {
                continue;
            };
            let answer = match msg["method"].as_str() {
                Some("initialize") => initialized(&msg, speaks, &budgets),
                _ if goes => break,
                Some("tools/call") if msg["params"]["name"] == LATER_TOOL => {
                    std::thread::sleep(slow);
                    json!({"jsonrpc": "2.0", "id": id,
                           "result": {"content": [{"type": "text", "text": "later"}]}})
                }
                _ => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            };
            if send_message(&mut writer, &answer.to_string()).is_err() {
                break;
            }
        }
        heard
    }

    /// A later spyc listening at `mcp`, serving one connection as
    /// [`stand_in`] does.
    fn later_spyc(
        mcp: &Path,
        speaks: &'static [&'static str],
        budgets: Value,
        slow: Duration,
    ) -> std::thread::JoinHandle<Vec<Value>> {
        let listener = UnixListener::bind(mcp).expect("bind the later spyc's socket");
        std::thread::spawn(move || {
            let (conn, _) = listener.accept().expect("the proxy connects");
            stand_in(conn, speaks, budgets, slow, false)
        })
    }

    /// The proxy over `stdin`, starting at a spyc that publishes
    /// `first_budgets` and goes at the first request after `initialize`, and
    /// following `jar`: what the agent read, and what the first spyc heard.
    fn through_a_follow(
        dir: &Path,
        jar: &LaterLookup,
        first_budgets: Value,
        stdin: &[Value],
    ) -> (Vec<Value>, Vec<Value>) {
        let (first, server_side) = UnixStream::pair().unwrap();
        let first_spyc = std::thread::spawn(move || {
            stand_in(
                server_side,
                &["2024-11-05"],
                first_budgets,
                Duration::ZERO,
                true,
            )
        });
        let stdin: String = stdin.iter().map(|m| m.to_string() + "\n").collect();
        let mut stdout = Vec::new();
        crate::state::with_state_root(dir, || {
            super::super::server::proxy_following(
                std::io::Cursor::new(stdin),
                &mut stdout,
                first,
                (None, None, Some(&jar.socket)),
                Duration::from_millis(200),
            )
        })
        .unwrap();
        let read = String::from_utf8_lossy(&stdout)
            .lines()
            .map(|l| serde_json::from_str(l).expect("the proxy writes JSON"))
            .collect();
        (read, first_spyc.join().expect("the first spyc ends"))
    }

    /// The agent's side of a proxy running on a thread of its own, which
    /// starts at a spyc that goes at the first request after `initialize`:
    /// the test writes the agent's lines one at a time, and reads what the
    /// proxy writes as it comes, so a request can reach the proxy after a
    /// follow.
    struct Staged {
        writer: UnixStream,
        reader: BufReader<UnixStream>,
        /// What the agent has read so far.
        read: Vec<Value>,
        proxy: std::thread::JoinHandle<()>,
        first_spyc: std::thread::JoinHandle<Vec<Value>>,
    }

    impl Staged {
        /// The proxy, starting at a spyc that publishes `first_budgets`, and
        /// following `jar`.
        fn start(dir: &Path, jar: &LaterLookup, first_budgets: Value) -> Self {
            let (first, server_side) = UnixStream::pair().unwrap();
            let first_spyc = std::thread::spawn(move || {
                stand_in(
                    server_side,
                    &["2024-11-05"],
                    first_budgets,
                    Duration::ZERO,
                    true,
                )
            });
            let (agent_end, proxy_end) = UnixStream::pair().unwrap();
            let _ = agent_end.set_read_timeout(Some(HANG_GUARD));
            let stdin = BufReader::new(proxy_end.try_clone().unwrap());
            let (dir, socket) = (dir.to_path_buf(), jar.socket.clone());
            let proxy = std::thread::spawn(move || {
                crate::state::with_state_root(&dir, || {
                    super::super::server::proxy_following(
                        stdin,
                        proxy_end,
                        first,
                        (None, None, Some(&socket)),
                        Duration::from_millis(200),
                    )
                })
                .unwrap();
            });
            Self {
                writer: agent_end.try_clone().unwrap(),
                reader: BufReader::new(agent_end),
                read: Vec::new(),
                proxy,
                first_spyc,
            }
        }

        /// Write `msgs`, a line each.
        fn say(&mut self, msgs: &[Value]) {
            for msg in msgs {
                writeln!(self.writer, "{msg}").expect("the proxy reads the agent's line");
            }
        }

        /// The proxy's next line; `None` once it has ended, or wrote nothing
        /// within [`HANG_GUARD`].
        fn hear(&mut self) -> Option<Value> {
            let mut line = String::new();
            match std::io::BufRead::read_line(&mut self.reader, &mut line) {
                Ok(0) | Err(_) => None,
                Ok(_) => {
                    let msg: Value = serde_json::from_str(&line).expect("the proxy writes JSON");
                    self.read.push(msg.clone());
                    Some(msg)
                }
            }
        }

        /// What the proxy writes, up to its answer to `id`.
        fn answer_to(&mut self, id: i64) -> Value {
            while let Some(msg) = self.hear() {
                if msg["id"] == id {
                    return msg;
                }
            }
            panic!("no answer to {id}: {:#?}", self.read)
        }

        /// Close the agent's side, as an agent that exits does: all the
        /// agent read, once the proxy has ended, and what the first spyc
        /// heard.
        fn done(mut self) -> (Vec<Value>, Vec<Value>) {
            let _ = self.writer.shutdown(Shutdown::Write);
            while self.hear().is_some() {}
            self.proxy.join().expect("the proxy ends");
            let first = self.first_spyc.join().expect("the first spyc ends");
            (self.read, first)
        }
    }

    /// The most the agent of a [`Staged`] proxy waits for its next line: a
    /// hang guard, past every wait in these tests.
    const HANG_GUARD: Duration = Duration::from_secs(60);

    /// The request the first spyc of a [`Staged`] proxy goes at, before the
    /// proxy follows its jar.
    fn going() -> Value {
        json!({"jsonrpc": "2.0", "id": 9, "method": "ping"})
    }

    /// #1440: a proxy that follows its jar to a later spyc waits on the later
    /// spyc's budget for a tool, which is longer than the first spyc's and
    /// than the proxy's own table: a call that outlasts the old budget is
    /// answered. Takes [`OUTLASTS`].
    #[test]
    fn after_a_follow_a_call_outlasting_the_old_budget_is_answered_within_the_new_one() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("later-spyc.sock");
        let later = later_spyc(
            &mcp,
            &["2024-11-05"],
            json!({LATER_TOOL: 60_000, "default": 5_000}),
            OUTLASTS,
        );
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let mut agent = Staged::start(dir.path(), &jar, json!({LATER_TOOL: 1_000}));
        agent.say(&[
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            going(),
        ]);
        // Answered once the proxy has followed the jar: the call after it
        // goes to the later spyc.
        agent.answer_to(9);
        agent.say(&[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": LATER_TOOL, "arguments": {}}})]);
        let (read, _) = agent.done();
        let answer = read.iter().find(|r| r["id"] == 1);
        assert_eq!(
            answer.map(|a| &a["result"]["content"][0]["text"]),
            Some(&json!("later")),
            "the call wasn't answered by the later spyc: {read:#?}"
        );
        let heard = later.join().expect("the later spyc ends");
        assert!(
            heard.iter().any(|m| m["params"]["name"] == LATER_TOOL),
            "premise: the call reached the later spyc: {heard:#?}"
        );
    }

    /// #1440: on a follow, the proxy replays `initialize` asking for the
    /// protocol version its session negotiated, not the newer one the agent
    /// first asked for; a later spyc that speaks the newer one too is asked
    /// for 2024-11-05 and answers it. The replay's reply isn't the agent's.
    #[test]
    fn a_follow_asks_for_the_version_the_session_negotiated() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("later-spyc.sock");
        let later = later_spyc(
            &mcp,
            &["2025-06-18", "2024-11-05"],
            json!({}),
            Duration::ZERO,
        );
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let mut agent = Staged::start(dir.path(), &jar, json!({}));
        agent.say(&[
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                   "params": {"protocolVersion": "2025-06-18"}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            going(),
        ]);
        // Answered once the proxy has followed the jar: the call after it
        // goes to the later spyc.
        agent.answer_to(9);
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        agent.say(&[list]);
        let (read, first) = agent.done();
        assert_eq!(
            first[0]["params"]["protocolVersion"], "2025-06-18",
            "premise: the agent asked the first spyc for the newer version"
        );
        let heard = later.join().expect("the later spyc ends");
        let replayed = heard
            .iter()
            .find(|m| m["method"] == "initialize")
            .expect("the follow replays initialize");
        assert_eq!(
            replayed["params"]["protocolVersion"], "2024-11-05",
            "{replayed}"
        );
        let replies = |id: i32| read.iter().filter(|r| r["id"] == id).count();
        assert_eq!(replies(0), 1, "{read:#?}");
        assert!(
            read.iter()
                .any(|r| r["id"] == 1 && r.get("result").is_some()),
            "the call after the follow wasn't answered: {read:#?}"
        );
    }

    /// #1989: a proxy whose connection ends after the spyc read a call, its jar
    /// still naming that same spyc, never sends the call to it again: the call
    /// reaches the spyc once, and the agent hears that its outcome is unknown.
    /// A `create_worktree` sent twice makes two worktrees.
    #[test]
    fn a_call_the_spyc_read_before_its_connection_ended_never_reaches_it_again() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("spyc.sock");
        let listener = UnixListener::bind(&mcp).expect("bind the stand-in spyc's socket");
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let first = UnixStream::connect(&mcp).expect("the proxy's first connection");
        // One spyc, this process: its first connection ends once it has read
        // the call, and the follow the jar sends the proxy on comes back to it.
        let spyc = std::thread::spawn(move || {
            let serve = |goes| {
                let (conn, _) = listener.accept().expect("a connection from the proxy");
                stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, goes)
            };
            let mut heard = serve(true);
            heard.extend(serve(false));
            heard
        });
        let stdin: String = [
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": "create_worktree", "arguments": {"branch": "b"}}}),
        ]
        .iter()
        .map(|m| m.to_string() + "\n")
        .collect();
        let mut stdout = Vec::new();
        crate::state::with_state_root(dir.path(), || {
            super::super::server::proxy_following(
                std::io::Cursor::new(stdin),
                &mut stdout,
                first,
                (None, None, Some(&jar.socket)),
                Duration::from_millis(200),
            )
        })
        .unwrap();
        // Wakes the stand-in's second accept when the proxy never came back;
        // otherwise it waits unaccepted.
        let _wake = UnixStream::connect(&mcp);
        let heard = spyc.join().expect("the stand-in spyc ends");
        let read: Vec<Value> = String::from_utf8_lossy(&stdout)
            .lines()
            .map(|l| serde_json::from_str(l).expect("the proxy writes JSON"))
            .collect();
        let calls = heard.iter().filter(|m| m["method"] == "tools/call").count();
        assert_eq!(
            calls, 1,
            "the call reached the spyc {calls} times: {heard:#?}"
        );
        let answer = read
            .iter()
            .find(|r| r["id"] == 1)
            .unwrap_or_else(|| panic!("the agent's call got no answer: {read:#?}"));
        assert!(
            answer["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("unknown")),
            "the agent wasn't told the call's outcome is unknown: {answer}"
        );
    }

    /// #1989: `initialize` is the one request a follow back to the same spyc
    /// sends again, as the follow replays it to every spyc it reaches: a spyc
    /// whose connection ended before it answered still binds the session.
    #[test]
    fn a_follow_back_to_the_same_spyc_sends_an_unanswered_initialize_again() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("spyc.sock");
        let listener = UnixListener::bind(&mcp).expect("bind the stand-in spyc's socket");
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let first = UnixStream::connect(&mcp).expect("the proxy's first connection");
        // Its first connection ends once it has read `initialize`, unanswered.
        let spyc = std::thread::spawn(move || {
            let (conn, _) = listener.accept().expect("the proxy's first connection");
            let read = read_lsp_message(&mut BufReader::new(conn)).expect("the proxy's initialize");
            let mut heard: Vec<Value> = vec![serde_json::from_str(&read).expect("JSON")];
            let (conn, _) = listener.accept().expect("a connection from the proxy");
            heard.extend(stand_in(
                conn,
                &["2024-11-05"],
                json!({}),
                Duration::ZERO,
                false,
            ));
            heard
        });
        let stdin = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}})
            .to_string()
            + "\n";
        let mut stdout = Vec::new();
        crate::state::with_state_root(dir.path(), || {
            super::super::server::proxy_following(
                std::io::Cursor::new(stdin),
                &mut stdout,
                first,
                (None, None, Some(&jar.socket)),
                Duration::from_millis(200),
            )
        })
        .unwrap();
        let _wake = UnixStream::connect(&mcp);
        let heard = spyc.join().expect("the stand-in spyc ends");
        let read = String::from_utf8_lossy(&stdout);
        let initializes = heard.iter().filter(|m| m["method"] == "initialize").count();
        assert_eq!(
            initializes, 2,
            "premise: the spyc heard initialize twice: {heard:#?}"
        );
        let answer: Value = serde_json::from_str(read.lines().next().unwrap_or_default())
            .unwrap_or_else(|_| panic!("the agent read no answer: {read}"));
        assert_eq!(answer["id"], 0, "{answer}");
        assert!(
            answer.get("result").is_some(),
            "the agent's initialize wasn't answered by the spyc: {answer}"
        );
    }

    /// What the agent read from the proxy, a message a line.
    fn agent_read(stdout: &[u8]) -> Vec<Value> {
        String::from_utf8_lossy(stdout)
            .lines()
            .map(|l| serde_json::from_str(l).expect("the proxy writes JSON"))
            .collect()
    }

    /// The agent's answer to its request `id`.
    fn answer_to(read: &[Value], id: i64) -> &Value {
        read.iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("request {id} got no answer: {read:#?}"))
    }

    /// Whether `answer` tells the agent its call's outcome is unknown, and
    /// to check before it tries the call again.
    fn told_unknown(answer: &Value) -> bool {
        answer["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("is unknown: check before trying it again"))
    }

    /// The proxy over `stdin`, starting at one spyc of this process's,
    /// listening at `mcp`, whose first connection goes at the first request
    /// after `initialize`, and following `jar`, if any: what the agent read,
    /// and what that spyc heard on both its connections.
    fn back_at_one_spyc(
        dir: &Path,
        mcp: &Path,
        jar: Option<&LaterLookup>,
        stdin: &[Value],
    ) -> (Vec<Value>, Vec<Value>) {
        let listener = UnixListener::bind(mcp).expect("bind the stand-in spyc's socket");
        let first = UnixStream::connect(mcp).expect("the proxy's first connection");
        let spyc = std::thread::spawn(move || {
            let serve = |goes| {
                let (conn, _) = listener.accept().expect("a connection from the proxy");
                stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, goes)
            };
            let mut heard = serve(true);
            heard.extend(serve(false));
            heard
        });
        let read = proxy_over(dir, first, jar, stdin);
        // Wakes the stand-in's second accept, at once ended, when the proxy
        // never came back.
        drop(UnixStream::connect(mcp));
        let heard = spyc.join().expect("the stand-in spyc ends");
        (read, heard)
    }

    /// The proxy over `stdin`, starting at `first` and following `jar`, if
    /// any: what the agent read.
    fn proxy_over(
        dir: &Path,
        first: UnixStream,
        jar: Option<&LaterLookup>,
        stdin: &[Value],
    ) -> Vec<Value> {
        let stdin: String = stdin.iter().map(|m| m.to_string() + "\n").collect();
        let mut stdout = Vec::new();
        crate::state::with_state_root(dir, || {
            super::super::server::proxy_following(
                std::io::Cursor::new(stdin),
                &mut stdout,
                first,
                (None, None, jar.map(|jar| jar.socket.as_path())),
                Duration::from_millis(200),
            )
        })
        .unwrap();
        agent_read(&stdout)
    }

    /// #1989: only `initialize` goes again to the same spyc. A
    /// `resources/read` the spyc read before its connection ended is answered
    /// that its outcome is unknown, like a call, and never reaches it again.
    #[test]
    fn only_initialize_goes_again_to_the_same_spyc() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("spyc.sock");
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let (read, heard) = back_at_one_spyc(
            dir.path(),
            &mcp,
            Some(&jar),
            &[
                json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                json!({"jsonrpc": "2.0", "id": 5, "method": "resources/read",
                       "params": {"uri": "spyc://context"}}),
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": "create_worktree", "arguments": {"branch": "b"}}}),
            ],
        );
        let reads = heard
            .iter()
            .filter(|m| m["method"] == "resources/read")
            .count();
        assert_eq!(
            reads, 1,
            "the read reached the spyc {reads} times: {heard:#?}"
        );
        let answer = answer_to(&read, 5);
        assert!(told_unknown(answer), "{answer}");
    }

    /// #1989: a call sent to the spyc that went, with no spyc taking the pane
    /// back within its wait, is told its outcome is unknown, never to try
    /// again: the spyc that went may have run it.
    #[test]
    fn a_call_whose_spyc_went_with_none_to_follow_is_told_its_outcome_is_unknown() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("nobody.sock");
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let (read, first) = through_a_follow(
            dir.path(),
            &jar,
            json!({}),
            &[
                json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": "register_scope", "arguments": {"paths": ["a"]}}}),
            ],
        );
        let calls = first.iter().filter(|m| m["method"] == "tools/call").count();
        assert_eq!(
            calls, 1,
            "premise: the spyc that went read the call: {first:#?}"
        );
        let answer = answer_to(&read, 1);
        assert!(told_unknown(answer), "{answer}");
    }

    /// #1989: a call sent after a follow, to the spyc the proxy followed to,
    /// and lost with that one, reaches no spyc again and is told its outcome
    /// is unknown: that spyc may have run it.
    #[test]
    fn a_call_sent_after_a_follow_and_lost_is_told_its_outcome_is_unknown() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("later-spyc.sock");
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let mut agent = Staged::start(dir.path(), &jar, json!({}));
        // The first spyc goes at `going`, and no spyc is at the jar's socket yet.
        agent.say(&[
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            going(),
        ]);
        let none = agent.answer_to(9);
        assert!(
            told_unknown(&none),
            "premise: no spyc took the pane back: {none}"
        );
        // The later spyc takes the jar and goes at the call too.
        let listener = UnixListener::bind(&mcp).expect("bind the later spyc's socket");
        let later = std::thread::spawn(move || {
            let (conn, _) = listener.accept().expect("the proxy connects");
            stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, true)
        });
        agent.say(&[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": "create_worktree", "arguments": {"branch": "b"}}})]);
        let (read, first) = agent.done();
        // Wakes the later spyc's accept, at once ended, when the proxy never came.
        drop(UnixStream::connect(&mcp));
        let later = later.join().expect("the later spyc ends");
        let calls = |heard: &[Value]| heard.iter().filter(|m| m["method"] == "tools/call").count();
        assert_eq!(
            calls(&first),
            0,
            "premise: the first spyc went before the call: {first:#?}"
        );
        assert_eq!(calls(&later), 1, "the later spyc: {later:#?}");
        let answer = answer_to(&read, 1);
        assert!(told_unknown(answer), "{answer}");
    }

    /// #1989: a call whose spyc went, with no jar to follow, is told its
    /// outcome is unknown: that spyc may have run it.
    #[test]
    fn a_call_whose_spyc_went_with_no_jar_is_told_its_outcome_is_unknown() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("spyc.sock");
        let (read, heard) = back_at_one_spyc(
            dir.path(),
            &mcp,
            None,
            &[
                json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": "create_worktree", "arguments": {"branch": "b"}}}),
            ],
        );
        let calls = heard.iter().filter(|m| m["method"] == "tools/call").count();
        assert_eq!(
            calls, 1,
            "the call reached the spyc {calls} times: {heard:#?}"
        );
        let answer = answer_to(&read, 1);
        assert!(told_unknown(answer), "{answer}");
    }

    /// #1989: a call the spyc that went may have read never reaches the spyc
    /// that takes the pane back, though that one is another process: the
    /// agent hears that its outcome is unknown. The spyc that went may have
    /// run it, and a `create_worktree` sent again makes a second worktree.
    #[test]
    fn a_call_in_flight_when_its_spyc_went_never_reaches_the_spyc_that_takes_the_pane_back() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("later-spyc.sock");
        let later = later_spyc(&mcp, &["2024-11-05"], json!({}), Duration::ZERO);
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let (read, first) = through_a_follow(
            dir.path(),
            &jar,
            json!({}),
            &[
                json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": "create_worktree", "arguments": {"branch": "b"}}}),
            ],
        );
        // Wakes the later spyc's accept, at once ended, when the proxy never came.
        drop(UnixStream::connect(&mcp));
        let later = later.join().expect("the later spyc ends");
        let calls = |heard: &[Value]| heard.iter().filter(|m| m["method"] == "tools/call").count();
        assert_eq!(
            calls(&first),
            1,
            "premise: the spyc that went read the call: {first:#?}"
        );
        assert!(
            later.iter().any(|m| m["method"] == "initialize"),
            "premise: the proxy followed the jar to the later spyc: {later:#?}"
        );
        assert_eq!(
            calls(&later),
            0,
            "the call reached the spyc that took the pane back: {later:#?}"
        );
        let answer = answer_to(&read, 1);
        assert!(told_unknown(answer), "{answer}");
    }

    /// #1989: a call whose wait runs out may still be running in the spyc, or
    /// have run: the agent hears that its outcome is unknown, as for a call
    /// lost with its spyc.
    #[test]
    fn a_call_whose_wait_ran_out_is_told_its_outcome_is_unknown() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let (first, server_side) = UnixStream::pair().unwrap();
        // A spyc that answers `initialize`, then reads on and answers nothing.
        let spyc = std::thread::spawn(move || {
            let mut writer = server_side.try_clone().expect("the stand-in's writer");
            let mut reader = BufReader::new(server_side);
            while let Ok(msg) = read_lsp_message(&mut reader) {
                let msg: Value = serde_json::from_str(&msg).expect("the proxy sends JSON");
                if msg["method"] == "initialize" {
                    let answer = initialized(&msg, &["2024-11-05"], &json!({}));
                    let _ = send_message(&mut writer, &answer.to_string());
                }
            }
        });
        let stdin: String = [
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        ]
        .iter()
        .map(|m| m.to_string() + "\n")
        .collect();
        let mut stdout = Vec::new();
        crate::state::with_state_root(dir.path(), || {
            super::super::server::proxy_following(
                std::io::Cursor::new(stdin),
                &mut stdout,
                first,
                (None, None, None),
                Duration::from_millis(200),
            )
        })
        .unwrap();
        spyc.join().expect("the stand-in spyc ends");
        let answer = answer_to(&agent_read(&stdout), 1).clone();
        assert!(told_unknown(&answer), "{answer}");
    }

    /// A stand-in spyc on `conn` that answers `initialize` and nothing else,
    /// and goes once it has heard `method` `times` times: what it heard.
    fn goes_once_heard(conn: UnixStream, method: &str, times: usize) -> Vec<Value> {
        let mut writer = conn.try_clone().expect("the stand-in's writer");
        let mut reader = BufReader::new(conn);
        let mut heard: Vec<Value> = Vec::new();
        while heard.iter().filter(|m| m["method"] == method).count() < times {
            let Ok(msg) = read_lsp_message(&mut reader) else {
                break;
            };
            let msg: Value = serde_json::from_str(&msg).expect("the proxy sends JSON");
            if msg["method"] == "initialize" {
                let answer = initialized(&msg, &["2024-11-05"], &json!({}));
                if send_message(&mut writer, &answer.to_string()).is_err() {
                    break;
                }
            }
            heard.push(msg);
        }
        heard
    }

    /// A call to `tool` with `id`.
    fn call(id: &Value, tool: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": tool, "arguments": {"branch": "b", "paths": ["a"]}}})
    }

    /// Every answer the agent read to its request `id`.
    fn answers_to<'a>(read: &'a [Value], id: &Value) -> Vec<&'a Value> {
        read.iter()
            .filter(|r| &r["id"] == id && r.get("method").is_none())
            .collect()
    }

    /// How many times `heard` holds the call with `id`.
    fn calls_with(heard: &[Value], id: &Value) -> usize {
        heard
            .iter()
            .filter(|m| m["method"] == "tools/call" && &m["id"] == id)
            .count()
    }

    /// #1989: two calls in flight when their spyc went, one with a string id,
    /// never reach the spyc the jar leads to, and each is told once, by its
    /// own id, that its outcome is unknown.
    #[test]
    fn two_calls_in_flight_never_reach_the_next_spyc_and_are_told_once_by_their_own_id() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("later-spyc.sock");
        let later = later_spyc(&mcp, &["2024-11-05"], json!({}), Duration::ZERO);
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let (first, server_side) = UnixStream::pair().unwrap();
        let first_spyc = std::thread::spawn(move || goes_once_heard(server_side, "tools/call", 2));
        let ids = [json!(1), json!("two")];
        let read = proxy_over(
            dir.path(),
            first,
            Some(&jar),
            &[
                json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                call(&ids[0], "create_worktree"),
                call(&ids[1], "register_scope"),
            ],
        );
        // Wakes the later spyc's accept, at once ended, when the proxy never came.
        drop(UnixStream::connect(&mcp));
        let later = later.join().expect("the later spyc ends");
        let first = first_spyc.join().expect("the first spyc ends");
        assert!(
            later.iter().any(|m| m["method"] == "initialize"),
            "premise: the proxy followed the jar to the later spyc: {later:#?}"
        );
        for id in &ids {
            assert_eq!(
                calls_with(&first, id),
                1,
                "premise: the spyc that went read call {id}: {first:#?}"
            );
            assert_eq!(
                calls_with(&later, id),
                0,
                "call {id} reached the later spyc: {later:#?}"
            );
            let answers = answers_to(&read, id);
            assert_eq!(answers.len(), 1, "call {id}'s answers: {read:#?}");
            assert!(told_unknown(answers[0]), "call {id}: {}", answers[0]);
        }
    }

    /// #1989: two calls in flight when the spyc's connection ended, with the
    /// jar leading back to that spyc: each reaches it once, the follow binds
    /// the session again with one `initialize`, and each call is told once,
    /// by its own id, that its outcome is unknown.
    #[test]
    fn two_calls_back_at_the_same_spyc_each_reach_it_once_and_are_told_once_by_their_own_id() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let mcp = dir.path().join("spyc.sock");
        let listener = UnixListener::bind(&mcp).expect("bind the stand-in spyc's socket");
        let jar = later_lookup(dir.path(), Vec::new(), later_fields(&mcp));
        let first = UnixStream::connect(&mcp).expect("the proxy's first connection");
        // One spyc, this process: its first connection ends once it has read
        // both calls, and the follow the jar sends the proxy on comes back to it.
        let spyc = std::thread::spawn(move || {
            let (conn, _) = listener.accept().expect("the proxy's first connection");
            let one = goes_once_heard(conn, "tools/call", 2);
            let (conn, _) = listener.accept().expect("a connection from the proxy");
            let two = stand_in(conn, &["2024-11-05"], json!({}), Duration::ZERO, false);
            (one, two)
        });
        let ids = [json!(1), json!(2)];
        let read = proxy_over(
            dir.path(),
            first,
            Some(&jar),
            &[
                json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                call(&ids[0], "create_worktree"),
                call(&ids[1], "register_scope"),
            ],
        );
        // Wakes the stand-in's second accept, at once ended, when the proxy
        // never came back.
        drop(UnixStream::connect(&mcp));
        let (one, two) = spyc.join().expect("the stand-in spyc ends");
        let inits = two.iter().filter(|m| m["method"] == "initialize").count();
        assert_eq!(inits, 1, "initialize on the second connection: {two:#?}");
        for id in &ids {
            assert_eq!(
                calls_with(&one, id),
                1,
                "premise: the first connection read call {id}: {one:#?}"
            );
            assert_eq!(calls_with(&two, id), 0, "call {id} went again: {two:#?}");
            let answers = answers_to(&read, id);
            assert_eq!(answers.len(), 1, "call {id}'s answers: {read:#?}");
            assert!(told_unknown(answers[0]), "call {id}: {}", answers[0]);
        }
    }

    /// #1989: a call the agent cancelled before its spyc went is never
    /// answered, nor sent again, and the request after the cancel is
    /// answered once.
    #[test]
    fn a_call_cancelled_before_its_spyc_went_is_never_answered() {
        let dir = tempfile::Builder::new()
            .prefix("pf")
            .tempdir_in("/tmp")
            .unwrap();
        let (first, server_side) = UnixStream::pair().unwrap();
        let spyc =
            std::thread::spawn(move || goes_once_heard(server_side, "notifications/cancelled", 1));
        let read = proxy_over(
            dir.path(),
            first,
            None,
            &[
                json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                call(&json!(1), "create_worktree"),
                json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                       "params": {"requestId": 1}}),
                json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
            ],
        );
        let heard = spyc.join().expect("the stand-in spyc ends");
        assert_eq!(
            calls_with(&heard, &json!(1)),
            1,
            "premise: the spyc read the call: {heard:#?}"
        );
        assert_eq!(
            heard.last().map(|m| &m["method"]),
            Some(&json!("notifications/cancelled")),
            "premise: the spyc went once it read the cancel: {heard:#?}"
        );
        let cancelled = answers_to(&read, &json!(1));
        assert!(
            cancelled.is_empty(),
            "the cancelled call was answered: {read:#?}"
        );
        let ping = answers_to(&read, &json!(2));
        assert_eq!(ping.len(), 1, "the ping's answers: {read:#?}");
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
