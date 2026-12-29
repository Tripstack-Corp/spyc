//! The control requests on spyc's MCP socket (#1406): `spyc/shutdown`, the
//! `spyc/unwritten` it asks first, `spyc/release` and `spyc/upgrade`. Every
//! process of the user reaches that socket, a hosted agent's shell included,
//! so each request must carry the token of the session jar spyc runs in, which
//! the loop checks (`McpCommand::Authorize`) before the request is acted on; a
//! spyc in no session jar of its own takes none. Each is a request, answered:
//! a refusal with why, so the asking `spyc attach`, `spyc shutdown` or
//! `:attach project` says it (a notification's refusal would reach its sender
//! as nothing, #1408).

use std::io::{self, Write};
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde_json::{Value, json};

use super::super::framing::{send_as_is, send_error, send_result};
use super::tell;
use crate::mcp_cmd::{
    McpCommand, McpRequest, McpResponse, ReleaseAnswer, UnwrittenArchive, WouldEnd,
};

/// The request `spyc attach` sends a spyc older than the one installed, once
/// the user says yes, to have it `:upgrade`: answered `{"upgrading": true}`
/// before it starts, or an error naming why it won't. Its `params.token` is
/// the session's (`control`).
pub(in crate::mcp) const UPGRADE_METHOD: &str = "spyc/upgrade";

/// The request `spyc shutdown` sends a session's spyc, once the user says yes,
/// to have it save the session and quit. A request, not a notification: a spyc
/// that predates it answers "Method not found" rather than nothing. Its
/// `params.token` is the session's (`control`), and `params.drop` names the
/// archives whose unwritten changes the user let go, as [`UNWRITTEN_METHOD`]
/// gave them: any other's, one's changed since, or every one's when an older
/// `spyc shutdown` sends none, are kept.
pub(in crate::mcp) const SHUTDOWN_METHOD: &str = "spyc/shutdown";

/// The request `spyc shutdown` sends before it asks its user: which archives
/// have unwritten changes, and what else isn't finished, in words:
/// `{"archives": [{"path": …, "state": …}, …], "unfinished": ["…", …]}`
/// ([`WouldEnd`]). A spyc from before #2785 sends no `unfinished`, and a
/// `spyc shutdown` from before it reads `archives` alone, so both keep their
/// shape. Its `params.token` is the session's (`control`).
pub(in crate::mcp) const UNWRITTEN_METHOD: &str = "spyc/unwritten";

/// The request `:attach project` sends another session's spyc to have it let
/// its session go for the asking spyc to take: `{"session": <id>}`, the file
/// it saved. Its `params.token` is the session's (`control`).
pub(in crate::mcp) const RELEASE_METHOD: &str = "spyc/release";

/// How long the socket thread waits for the loop to release its session: a
/// save, which resolves each agent's conversation from its files.
const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// The error code of a control request whose loop didn't answer within the
/// socket thread's wait, and may still act on it (#1492). `spyc attach`
/// reads it as no answer, never as a refusal; a `spyc attach` of a later
/// install reads it from this spyc, so the number is fixed.
pub(in crate::mcp) const LOOP_DIDNT_ANSWER: i32 = -32001;

/// Why the loop's answer to a command can't be used: it said why not, or it
/// didn't answer within the wait, and may still act on the command.
#[derive(Debug)]
enum NotAnswered {
    Said(String),
    Late,
}

impl std::fmt::Display for NotAnswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Said(why) => f.write_str(why),
            Self::Late => f.write_str("spyc didn't answer"),
        }
    }
}

impl From<NotAnswered> for String {
    fn from(not: NotAnswered) -> Self {
        not.to_string()
    }
}

/// The loop's JSON answer to `command`, or why there is none, within `wait`.
fn ask_within(
    tx: &Sender<McpRequest>,
    command: McpCommand,
    wait: std::time::Duration,
) -> Result<Value, NotAnswered> {
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    tx.send(McpRequest {
        command,
        reply: reply_tx,
        project: None,
        pane_id: None,
        conn: None,
    })
    .map_err(|_| NotAnswered::Said("spyc's loop has gone".into()))?;
    match reply_rx.recv_timeout(wait) {
        Ok(McpResponse::Ok { message }) => {
            serde_json::from_str(&message).map_err(|e| NotAnswered::Said(e.to_string()))
        }
        Ok(McpResponse::Error { message }) => Err(NotAnswered::Said(message)),
        Err(_) => Err(NotAnswered::Late),
    }
}

/// How long the socket thread waits for the loop's word on a token.
const AUTHORIZE_WAIT: Duration = Duration::from_secs(5);

/// How long it waits for the loop to say whether it will upgrade, or which
/// archives have unwritten changes: a look, nothing started.
const UPGRADE_ANSWER_WAIT: Duration = Duration::from_secs(5);

/// How long the loop may hold `command`, a control request, before it answers
/// it: half of what its socket thread waits, so that what the answer needs, a
/// release's save above all, has the rest. `None` for one that isn't held.
pub fn held_at_most(command: &McpCommand) -> Option<Duration> {
    match command {
        McpCommand::Upgrade { .. } => Some(UPGRADE_ANSWER_WAIT / 2),
        McpCommand::Release { .. } => Some(loop_wait() / 2),
        _ => None,
    }
}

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
        Err(said) => Err(said.into()),
        Ok(_) => Err(format!("refused {method}: {refused}")),
    }
}

/// `spyc/shutdown`, `spyc/unwritten`, `spyc/release` or `spyc/upgrade`,
/// answered on `w`: refused, with why, unless authorized; an upgrade is answered
/// `{"upgrading": true}` once the loop has checked what it needs, else why
/// not. `conn` is the asking connection, which a release hands the loop.
pub(super) fn request(
    w: &mut impl Write,
    id: &Value,
    method: &str,
    params: &Value,
    cmd_tx: Option<&Sender<McpRequest>>,
    conn: Option<std::os::unix::net::UnixStream>,
) -> io::Result<()> {
    let Some(tx) = cmd_tx else {
        return send_error(w, id.clone(), -32000, "spyc didn't answer");
    };
    if let Err(why) = authorized(tx, method, params) {
        return send_error(w, id.clone(), -32000, &why);
    }
    match method {
        RELEASE_METHOD => release(w, id, tx, conn),
        UPGRADE_METHOD => upgrade(w, id, tx),
        UNWRITTEN_METHOD => {
            match ask_within(tx, McpCommand::UnwrittenArchives, UPGRADE_ANSWER_WAIT) {
                Ok(answer) => send_as_is(w, id, &answer),
                Err(why) => send_error(w, id.clone(), -32000, &why.to_string()),
            }
        }
        _ => {
            let drop = archives(&params["drop"]);
            crate::pause::at("shutdown.answer");
            let write = || send_result(w, id, json!({}));
            written_then(tx, write, |unanswered| McpCommand::Shutdown {
                drop,
                unanswered,
            })
        }
    }
}

/// `spyc/upgrade`, authorized: the loop's answer written on `w`, then the
/// loop told how the write went, before which it doesn't upgrade (#2697).
fn upgrade(w: &mut impl Write, id: &Value, tx: &Sender<McpRequest>) -> io::Result<()> {
    static ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ask = ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let asked = ask_within(tx, McpCommand::Upgrade { ask }, UPGRADE_ANSWER_WAIT);
    crate::pause::at("upgrade.answer");
    let write = || match asked {
        Ok(answer) => send_result(w, id, answer),
        // The loop may yet take the upgrade up (`accept_upgrade`), so this is
        // no refusal (#1492).
        Err(NotAnswered::Late) => send_error(
            w,
            id.clone(),
            LOOP_DIDNT_ANSWER,
            "spyc's loop didn't answer spyc/upgrade in time, and may still upgrade",
        ),
        Err(why) => send_error(w, id.clone(), -32000, &why.to_string()),
    };
    written_then(tx, write, |unwritten| McpCommand::UpgradeAnswered {
        ask,
        unwritten,
    })
}

/// `write`, then the loop told `word` of why it failed, if it did: a panic in
/// it too, or the loop would wait for a word that never comes.
fn written_then(
    tx: &Sender<McpRequest>,
    write: impl FnOnce() -> io::Result<()>,
    word: impl FnOnce(Option<String>) -> McpCommand,
) -> io::Result<()> {
    let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(write))
        .unwrap_or_else(|_| Err(io::Error::other("it panicked")));
    tell(tx, word(written.as_ref().err().map(ToString::to_string)));
    written
}

/// The archives of the list `value`; none when it isn't one.
fn archives(value: &Value) -> Vec<UnwrittenArchive> {
    let list = value.as_array().map_or(&[][..], Vec::as_slice);
    list.iter()
        .filter_map(|v| serde::Deserialize::deserialize(v).ok())
        .collect()
}

/// What `reply`, the whole answer to [`UNWRITTEN_METHOD`], says; `None` from a
/// spyc that predates the question. It must name the archives. A spyc that
/// names no unfinished work, or in a shape this one can't read, doesn't say.
pub(in crate::mcp) fn would_end(reply: &Value) -> anyhow::Result<Option<WouldEnd>> {
    if reply["error"]["code"] == -32601 {
        return Ok(None);
    }
    if let Some(why) = reply["error"]["message"].as_str() {
        anyhow::bail!("{why}");
    }
    let result = &reply["result"];
    anyhow::ensure!(
        result["archives"].is_array(),
        "its answer names no archives: {reply}"
    );
    Ok(Some(WouldEnd {
        archives: archives(&result["archives"]),
        unfinished: serde::Deserialize::deserialize(&result["unfinished"]).ok(),
    }))
}

/// How long the socket thread waits for the loop to take up `spyc/release`:
/// `RELEASE_WAIT`, or in a debug build `SPYC_RELEASE_LOOP_WAIT_MS`, for a
/// test of a loop that answers past it (#1945). A release build reads no
/// environment for it.
#[cfg(debug_assertions)]
fn loop_wait() -> Duration {
    spyc_jar::knobs::var("SPYC_RELEASE_LOOP_WAIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(RELEASE_WAIT, Duration::from_millis)
}

#[cfg(not(debug_assertions))]
const fn loop_wait() -> Duration {
    RELEASE_WAIT
}

/// `spyc/release`, authorized: the loop's answer written on `w`, then the
/// loop told whether it was (#1943). The loop lets no jar go before that
/// word, and none unless its answer was written: an error written in its
/// place (the loop answered too late) is no answer. The write begins only
/// if the loop's wait for the word hasn't ended first, and a write that fails
/// closes the asking connection (#1947).
fn release(
    w: &mut impl Write,
    id: &Value,
    tx: &Sender<McpRequest>,
    conn: Option<std::os::unix::net::UnixStream>,
) -> io::Result<()> {
    let (writer, answer) = ReleaseAnswer::new(conn);
    let asked = ask_within(tx, McpCommand::Release { answer }, loop_wait());
    crate::pause::at("release.answer");
    let (written, word) = match asked {
        Ok(answer) => {
            if !writer.begin() {
                // The loop kept its session and closed the connection.
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "spyc kept its session before its answer to spyc/release was written",
                ));
            }
            let written = write_answer(w, id, answer);
            let word = match &written {
                Ok(()) => Ok(()),
                Err(e) => {
                    writer.failed();
                    Err(format!("its write failed: {e:#}"))
                }
            };
            (written, word)
        }
        Err(why) => {
            let word = Err(format!("the spyc that asked was told: {why}"));
            (send_error(w, id.clone(), -32000, &why.to_string()), word)
        }
    };
    crate::pause::at("release.written");
    writer.say(word);
    written
}

/// The loop's answer to `spyc/release`, written on `w` (#1947). A panic
/// while it is written is caught and judged by what went: the answer was
/// written if its last byte was, and otherwise the write failed. Either way
/// the loop gets its word, so it never keeps a session whose answer went.
fn write_answer(w: &mut impl Write, id: &Value, answer: Value) -> io::Result<()> {
    let body = json!({ "jsonrpc": "2.0", "id": id, "result": answer }).to_string();
    let head = format!("Content-Length: {}\r\n\r\n", body.len());
    let whole = head.len() + body.len();
    let mut out = Counted { w, sent: 0 };
    let wrote = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        write_frame(&mut out, &head, &body)
    }));
    match wrote {
        Ok(written) => written,
        Err(_) if out.sent == whole => Ok(()),
        Err(_) => Err(io::Error::other(format!(
            "it panicked with {} of the answer's {whole} bytes sent",
            out.sent
        ))),
    }
}

/// The answer's frame, `head` then `body`, written on `w`. In a debug build
/// `SPYC_HANDOVER_FAULT`'s `probe.release-unwritten` writes none of it and
/// `probe.release-part-written` writes part, each then failing as a write
/// does; `probe.release-panic-part` panics part-way and
/// `probe.release-panic-written` just after its last byte; and
/// `probe.release-slow-write` waits 3 s before its first byte.
fn write_frame(w: &mut impl Write, head: &str, body: &str) -> io::Result<()> {
    use crate::handover_fault::probe;
    if probe("release-unwritten") {
        return Err(io::Error::other(
            "not written, as SPYC_HANDOVER_FAULT asked",
        ));
    }
    if probe("release-slow-write") {
        std::thread::sleep(Duration::from_secs(3));
    }
    w.write_all(head.as_bytes())?;
    let half = &body.as_bytes()[..body.len() / 2];
    if probe("release-part-written") {
        w.write_all(half)?;
        w.flush()?;
        return Err(io::Error::other(
            "written part-way, as SPYC_HANDOVER_FAULT asked",
        ));
    }
    if probe("release-panic-part") {
        w.write_all(half)?;
        w.flush()?;
        panic!("part-way through the answer, as SPYC_HANDOVER_FAULT asked");
    }
    w.write_all(body.as_bytes())?;
    w.flush()?;
    if !probe("release-panic-written") {
        return Ok(());
    }
    panic!("after the answer's last byte, as SPYC_HANDOVER_FAULT asked");
}

/// A writer that counts the bytes its inner writer took: on a socket, the
/// bytes that went.
struct Counted<'a, W> {
    w: &'a mut W,
    sent: usize,
}

impl<W: Write> Write for Counted<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.w.write(buf)?;
        self.sent += n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A writer that takes `room` bytes, then panics: at the write after
    /// them, or at a flush once it has taken them all.
    struct PanicsAfter {
        took: Vec<u8>,
        room: usize,
    }

    impl Write for PanicsAfter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let left = self.room - self.took.len();
            assert!(left > 0, "a panic after {} bytes", self.took.len());
            let n = buf.len().min(left);
            self.took.extend_from_slice(&buf[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            assert!(
                self.took.len() < self.room,
                "a panic at the flush after the last byte"
            );
            Ok(())
        }
    }

    fn whole_answer() -> Vec<u8> {
        let mut whole = Vec::new();
        write_answer(&mut whole, &json!(7), json!({ "session": "CUMIN" })).unwrap();
        whole
    }

    #[test]
    fn a_panic_after_the_answers_last_byte_leaves_it_written() {
        let whole = whole_answer();
        let mut w = PanicsAfter {
            took: Vec::new(),
            room: whole.len(),
        };
        let written = write_answer(&mut w, &json!(7), json!({ "session": "CUMIN" }));
        assert!(written.is_ok(), "{written:?}");
        assert_eq!(w.took, whole);
    }

    #[test]
    fn a_panic_before_the_answers_last_byte_is_a_failed_write() {
        let whole = whole_answer();
        for room in [1, whole.len() / 2, whole.len() - 1] {
            let mut w = PanicsAfter {
                took: Vec::new(),
                room,
            };
            let written = write_answer(&mut w, &json!(7), json!({ "session": "CUMIN" }));
            let why = written.expect_err("a write cut short by a panic is no answer");
            let sent = format!("{room} of the answer's {} bytes", whole.len());
            assert!(why.to_string().contains(&sent), "{why:#}");
        }
    }
}

#[cfg(test)]
mod would_end_tests {
    use super::*;

    fn read(result: &Value) -> WouldEnd {
        would_end(&json!({ "result": result }))
            .unwrap()
            .expect("an answer")
    }

    /// A spyc from before #2785 names the archives alone, and a later one may say
    /// more, or say it otherwise: the archives are read from each.
    #[test]
    fn an_older_and_a_newer_spycs_answer_are_read() {
        let archives = json!([{ "path": "/w/pkg.zip", "state": "1" }]);
        let older = read(&json!({ "archives": archives }));
        assert_eq!(older.unfinished, None, "an older spyc said it has none");
        let this = read(&json!({ "archives": archives, "unfinished": ["a.txt is still open"] }));
        assert_eq!(this.unfinished, Some(vec!["a.txt is still open".into()]));
        let newer = read(&json!({ "archives": archives, "unfinished": [{ "what": 1 }], "x": 2 }));
        assert_eq!(newer.unfinished, None, "unread, and said to be none");
        for each in [older, this, newer] {
            assert_eq!(each.archives.len(), 1);
            assert_eq!(each.archives[0].path, "/w/pkg.zip");
        }
    }

    #[test]
    fn a_spyc_that_predates_the_question_isnt_one_that_failed() {
        let error = |code: i32| json!({ "error": { "code": code, "message": "no" } });
        assert_eq!(would_end(&error(-32601)).unwrap(), None);
        assert!(would_end(&error(-32000)).is_err());
        assert!(would_end(&json!({ "result": {} })).is_err());
    }
}
