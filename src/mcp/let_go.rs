//! `spyc/detach`: `spyc attach -d` asks a spyc that runs straight in its terminal,
//! in no session jar, to hand its session to one, as `^d` there does, for the
//! asker to attach to. Such a spyc has no jar's token to check a request by
//! (`protocol::control`), and every process of the user reaches its socket, a
//! hosted agent's shell included. So it makes a token as it starts to listen,
//! kept in memory and, for the asker, `0600` beside its socket as
//! `mcp-<pid>.token`; what a request carries is compared with the copy in
//! memory, never the file, which another process may have written.
//!
//! The answer comes in two parts. A notification, [`UNDER_WAY`], says that the
//! loop took the ask up; until then the socket thread can withdraw it
//! ([`Withdraw`]), so a loop that waits on a foreground program detaches nothing
//! later. The reply says how the handover went: the name the session's jar is
//! at, or why it stays. A connection that ends between the two says neither,
//! as when the old spyc has gone before the reply was written, and the asker
//! looks at the session itself.

use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

use super::framing::{read_lsp_message, send_error, send_message, send_result};
use super::protocol::LOOP_DIDNT_ANSWER;
use crate::mcp_cmd::{McpCommand, McpRequest, McpResponse};

/// The request. `params`: the `token`, the saved `session`'s id, and `by`, who
/// asks ([`By`]).
pub(super) const DETACH_METHOD: &str = "spyc/detach";

/// The notification that the loop took the ask up.
const UNDER_WAY: &str = "spyc/detaching";

/// How long the socket thread waits for the loop to take an ask up or refuse
/// it, and the asker, a little longer, for either.
const LOOP_WAIT: Duration = Duration::from_secs(5);
const ANSWER_WAIT: Duration = Duration::from_secs(10);

/// The longest text of an asker's that is shown.
const BY_AT_MOST: usize = 60;

/// This spyc's token, when it has one.
static TOKEN: OnceLock<String> = OnceLock::new();

fn token_path(state_dir: &Path, pid: u32) -> PathBuf {
    state_dir.join(format!("mcp-{pid}.token"))
}

/// Make this spyc's token and keep it in `state_dir`, unless it runs in a
/// session jar, whose own token is the session's.
pub(super) fn make_token(state_dir: &Path) {
    if crate::pane::jar::session::own_session().is_some() {
        return;
    }
    let token = TOKEN.get_or_init(|| {
        let half = || uuid::Uuid::new_v4().simple().to_string();
        half() + &half()
    });
    let path = token_path(state_dir, std::process::id());
    if let Err(e) = crate::state::private::write(&path, token.as_bytes()) {
        super::mcp_log(&format!("socket: no token for spyc/detach: {e:#}"));
    }
}

/// Remove this spyc's token's file.
pub(super) fn forget_token(state_dir: &Path) {
    let _ = crate::state::private::remove(&token_path(state_dir, std::process::id()));
}

/// Whether `given` is `want`, in time that doesn't depend on where they differ.
fn same(want: &str, given: &str) -> bool {
    want.len() == given.len()
        && (want.bytes().zip(given.bytes())).fold(0, |differ, (a, b)| differ | (a ^ b)) == 0
}

/// Who takes a session: the process that asks, and its terminal.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct By {
    pub pid: u32,
    #[serde(default)]
    pub tty: Option<String>,
    #[serde(default)]
    pub ssh: bool,
}

impl std::fmt::Display for By {
    /// Its terminal's name is the asker's word: cleaned.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "`spyc attach -d`")?;
        if let Some(tty) = &self.tty {
            write!(f, " on {}", spyc_jar::clean::shown(tty, BY_AT_MOST))?;
        }
        let over = if self.ssh { " over SSH" } else { "" };
        write!(f, "{over} (pid {})", self.pid)
    }
}

const WAITING: u8 = 0;
const TAKEN_UP: u8 = 1;
const WITHDRAWN: u8 = 2;

/// How a handover went: the session's name, or why it stays.
type Went = Result<String, String>;

/// An ask, as the loop gets it.
#[derive(Debug)]
pub struct DetachAsk {
    /// The saved session the asker means.
    pub session: u64,
    pub by: By,
    word: Arc<AtomicU8>,
    went: Sender<Went>,
}

/// The socket thread's half of a [`DetachAsk`].
#[derive(Debug)]
struct Withdraw(Arc<AtomicU8>);

/// Move `word` on from waiting: only one side does.
fn settle(word: &AtomicU8, to: u8) -> bool {
    (word.compare_exchange(WAITING, to, Ordering::SeqCst, Ordering::SeqCst)).is_ok()
}

impl Withdraw {
    /// Whether the ask is withdrawn: not once the loop took it up.
    fn withdraw(&self) -> bool {
        settle(&self.0, WITHDRAWN)
    }
}

impl DetachAsk {
    fn new(session: u64, by: By) -> (Withdraw, Receiver<Went>, Self) {
        let word = Arc::new(AtomicU8::new(WAITING));
        let (went, outcome) = channel();
        let ask = Self {
            session,
            by,
            word: Arc::clone(&word),
            went,
        };
        (Withdraw(word), outcome, ask)
    }

    /// Whether the loop may act on it: not once its asker was told no.
    pub fn take_up(&self) -> bool {
        settle(&self.word, TAKEN_UP)
    }

    /// Who asks, and where the outcome goes.
    pub fn into_taker(self) -> Taker {
        Taker {
            by: self.by,
            went: self.went,
        }
    }

    /// An ask for a test that drives the loop, and where its outcome lands.
    #[cfg(test)]
    pub fn of(session: u64, pid: u32) -> (Self, Receiver<Went>) {
        let by = By {
            pid,
            tty: None,
            ssh: false,
        };
        let (_, outcome, ask) = Self::new(session, by);
        (ask, outcome)
    }
}

/// Who takes this session, once the loop agreed.
#[derive(Debug)]
pub struct Taker {
    pub by: By,
    went: Sender<Went>,
}

impl Taker {
    /// Tell the asker how the handover went.
    pub fn tell(&self, went: Went) {
        // One that has left hears nothing.
        let _ = self.went.send(went);
    }
}

/// Whether the peer of `conn` has closed it: one that asked a suspended spyc
/// and gave up.
fn left(conn: Option<&UnixStream>) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    conn.is_some_and(|conn| {
        let mut look = [PollFd::new(conn, PollFlags::IN)];
        poll(&mut look, Some(&Timespec::default())).is_ok()
            && look[0].revents().contains(PollFlags::HUP)
    })
}

/// Why the loop didn't agree, and the error code that says it.
type Refused = (i32, String);

/// Put the ask to the loop: `Ok` once it has begun the handover.
fn put(tx: &Sender<McpRequest>, ask: DetachAsk, mine: &Withdraw) -> Result<(), Refused> {
    let gone = || {
        let why = "it is ending; `spyc attach` again in a moment";
        (-32000, why.to_string())
    };
    let (reply, answer) = channel();
    tx.send(McpRequest {
        command: McpCommand::Detach { ask },
        reply,
        project: None,
        pane_id: None,
        conn: None,
    })
    .map_err(|_| gone())?;
    let answered = match answer.recv_timeout(LOOP_WAIT) {
        Err(RecvTimeoutError::Timeout) if mine.withdraw() => {
            return Err((LOOP_DIDNT_ANSWER, "its loop didn't answer in time".into()));
        }
        // Taken up just then: it answers.
        Err(RecvTimeoutError::Timeout) => answer.recv().map_err(|_| gone())?,
        answered => answered.map_err(|_| gone())?,
    };
    match answered {
        McpResponse::Error { message } => Err((-32000, message)),
        McpResponse::Ok { .. } => Ok(()),
    }
}

/// `spyc/detach`, answered on `w`.
pub(super) fn request(
    w: &mut impl Write,
    id: &Value,
    params: &Value,
    cmd_tx: Option<&Sender<McpRequest>>,
    conn: Option<&UnixStream>,
) -> io::Result<()> {
    let refuse = |w: &mut _, code, why: &str| send_error(w, id.clone(), code, why);
    let Some(tx) = cmd_tx else {
        return refuse(w, -32000, "spyc didn't answer");
    };
    let token = params["token"].as_str().unwrap_or_default();
    if !TOKEN.get().is_some_and(|want| same(want, token)) {
        let why = "its token isn't this spyc's";
        super::protocol::tell(
            tx,
            McpCommand::Authorize {
                method: DETACH_METHOD.into(),
                token: None,
                refused: Some(why.into()),
            },
        );
        return refuse(w, -32000, why);
    }
    let by: Option<By> = serde::Deserialize::deserialize(&params["by"]).ok();
    let (Some(session), Some(by)) = (params["session"].as_u64(), by) else {
        return refuse(w, -32602, "it names no session, or not who asks");
    };
    if left(conn) {
        return Ok(());
    }
    let (mine, outcome, ask) = DetachAsk::new(session, by);
    if let Err((code, why)) = put(tx, ask, &mine) {
        return refuse(w, code, &why);
    }
    // A write that fails has no one to read it; the handover goes on.
    let under_way = json!({ "jsonrpc": "2.0", "method": UNDER_WAY });
    send_message(w, &under_way.to_string())?;
    match outcome.recv() {
        Ok(Ok(name)) => send_result(w, id, json!({ "session": super::answer::cleaned(&name) })),
        Ok(Err(why)) => refuse(w, -32000, &why),
        Err(_) => refuse(w, -32000, "it ended before it said how the handover went"),
    }
}

/// What came of [`ask`], when the session may have moved.
#[derive(Debug, PartialEq, Eq)]
pub enum Moved {
    /// Into the jar at this name.
    To(String),
    /// It took the ask up, or may have, and its connection ended with no more
    /// said.
    Unsaid,
}

/// Why a spyc didn't hand its session over.
#[derive(Debug, PartialEq, Eq)]
pub enum Kept {
    /// It has no token for this, or doesn't know the request.
    Older,
    /// Nothing listens at its socket.
    Unreached,
    /// It took the request and says nothing.
    Silent,
    /// Its loop answers nothing, its socket thread does.
    Busy,
    /// It says why.
    Said(String),
}

/// Whether the spyc `pid` takes connections at its MCP socket.
pub fn listens(pid: u32) -> bool {
    super::socket_path_for(pid).is_some_and(|sock| super::reach(&sock).is_ok())
}

/// Whether the spyc `pid` listens and keeps no token to ask it by, as one from
/// before it could be asked.
pub fn is_older(pid: u32) -> bool {
    listens(pid) && !keeps_token(pid)
}

/// Whether the spyc `pid` listens and can be asked to hand its session over.
pub fn can_be_asked(pid: u32) -> bool {
    listens(pid) && keeps_token(pid)
}

fn keeps_token(pid: u32) -> bool {
    super::state_dir().is_some_and(|state| token_path(&state, pid).exists())
}

/// Ask the spyc `pid` to hand the saved session `session` to a jar of its own,
/// calling `under_way` once it has begun. From then no clock bounds the wait: it
/// ends with its answer or with the connection.
pub fn ask(pid: u32, session: u64, by: &By, under_way: impl FnOnce()) -> Result<Moved, Kept> {
    let state = super::state_dir().ok_or(Kept::Older)?;
    let stream =
        super::reach(&state.join(format!("mcp-{pid}.sock"))).map_err(|_| Kept::Unreached)?;
    let token =
        crate::state::private::read_to_string(&token_path(&state, pid)).map_err(|_| Kept::Older)?;
    let params = json!({ "token": token, "session": session, "by": by });
    ask_on(stream, &params, ANSWER_WAIT, under_way)
}

/// [`ask`], on a connection already made, up to `wait` for the first word.
fn ask_on(
    mut stream: UnixStream,
    params: &Value,
    wait: Duration,
    under_way: impl FnOnce(),
) -> Result<Moved, Kept> {
    let ended = |e: &io::Error| match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Kept::Silent,
        _ => Kept::Unreached,
    };
    stream.set_read_timeout(Some(wait)).map_err(|e| ended(&e))?;
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": DETACH_METHOD, "params": params });
    send_message(&mut stream, &request.to_string()).map_err(|e| ended(&e))?;
    let mut reader = io::BufReader::new(&stream);
    let mut read =
        || read_lsp_message(&mut reader).map(|m| serde_json::from_str(&m).unwrap_or(Value::Null));
    let mut first = read().map_err(|e| ended(&e))?;
    if first["method"] == UNDER_WAY {
        under_way();
        let _ = stream.set_read_timeout(None);
        let Ok(reply) = read() else {
            return Ok(Moved::Unsaid);
        };
        first = reply;
    }
    if let Some(name) = first["result"]["session"].as_str() {
        return Ok(Moved::To(name.to_owned()));
    }
    let why = first["error"]["message"]
        .as_str()
        .unwrap_or("its answer says nothing");
    Err(match first["error"]["code"].as_i64() {
        Some(-32601) => Kept::Older,
        Some(code) if code == i64::from(LOOP_DIDNT_ANSWER) => Kept::Busy,
        _ => Kept::Said(why.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ask is acted on or withdrawn, never both, whichever comes first.
    #[test]
    fn an_ask_withdrawn_is_never_taken_up() {
        let by = By {
            pid: 1,
            tty: None,
            ssh: false,
        };
        let (mine, _outcome, ask) = DetachAsk::new(1, by.clone());
        assert!(mine.withdraw());
        assert!(!ask.take_up(), "taken up once its asker was told no");
        let (mine, _outcome, ask) = DetachAsk::new(1, by);
        assert!(ask.take_up());
        assert!(!mine.withdraw(), "withdrawn once the loop acts on it");
    }

    /// Who took a session is told on its old terminal: the asker's words
    /// can't draw there.
    #[test]
    fn who_took_it_is_shown_cleaned() {
        let by = By {
            pid: 7,
            tty: Some("/dev/\u{1b}[2Jpts/4".into()),
            ssh: true,
        };
        let shown = by.to_string();
        assert!(!shown.contains('\u{1b}'), "{shown:?}");
        assert!(shown.contains("over SSH (pid 7)"), "{shown}");
    }

    #[test]
    fn only_the_whole_token_is_the_token() {
        assert!(same("abc", "abc"));
        for given in ["", "ab", "abd", "abcd"] {
            assert!(!same("abc", given), "{given:?}");
        }
    }

    /// What the spyc at the other end sends decides what the asker makes of
    /// it.
    #[test]
    fn the_askers_reading_of_each_answer() {
        let frame = |v: Value| {
            let v = v.to_string();
            format!("Content-Length: {}\r\n\r\n{v}", v.len())
        };
        let error = |code: i32| {
            frame(json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": code, "message": "no" } }))
        };
        let begun = frame(json!({ "jsonrpc": "2.0", "method": UNDER_WAY }));
        let done = frame(json!({ "jsonrpc": "2.0", "id": 1, "result": { "session": "ANISE" } }));
        for (sent, stays, want) in [
            (begun.clone() + &done, false, Ok(Moved::To("ANISE".into()))),
            (begun.clone(), false, Ok(Moved::Unsaid)),
            (begun + &error(-32000), false, Err(Kept::Said("no".into()))),
            (error(-32601), false, Err(Kept::Older)),
            (error(LOOP_DIDNT_ANSWER), false, Err(Kept::Busy)),
            (String::new(), false, Err(Kept::Unreached)),
            (String::new(), true, Err(Kept::Silent)),
        ] {
            let (mine, mut theirs) = UnixStream::pair().unwrap();
            theirs.write_all(sent.as_bytes()).unwrap();
            let open = theirs.try_clone().unwrap();
            if !stays {
                theirs.shutdown(std::net::Shutdown::Write).unwrap();
            }
            let got = ask_on(mine, &Value::Null, Duration::from_millis(200), || {});
            assert_eq!(got, want, "{sent:?}");
            drop(open);
        }
    }

    /// An asker that left before the ask was read has it dropped.
    #[test]
    fn an_asker_that_left_is_seen_to_have() {
        let (mine, theirs) = UnixStream::pair().unwrap();
        assert!(!left(Some(&mine)));
        // A program another test starts holds a copy of `theirs` until its
        // `exec`, and a drop alone leaves that open (#2765).
        theirs.shutdown(std::net::Shutdown::Both).unwrap();
        drop(theirs);
        assert!(left(Some(&mine)));
    }
}
