//! #2180: what the agent said just before its input ended reaches the spyc:
//! the proxy writes what it queued before it ends.

// The guards that tell test files from production read this, not the
// inline `mod tests` that declares the module.
#![cfg(test)]

use std::io::{self, BufReader, Cursor};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use super::{IO_TIMEOUT, LOOK_AGAIN};
use crate::mcp::framing::read_lsp_message;
use crate::patience::Patience;

/// More than a socket holds unread, so the proxy's write of it waits until
/// the spyc reads.
const PAST_THE_SOCKET: usize = 4 << 20;

/// How long the spyc stays busy once the proxy has taken all the agent said:
/// its pace, well inside the proxy's wait for it. A proxy that ends without
/// writing what it queued has long closed by then.
const BUSY: Duration = Duration::from_millis(500);

/// The agent's input: two notifications, the first [`PAST_THE_SOCKET`], then
/// `rest`. The proxy's reader drops it once it has told the loop how it
/// ended, which disconnects `_told`.
struct LastWords {
    lines: Cursor<Vec<u8>>,
    _told: mpsc::Sender<()>,
}

impl LastWords {
    fn then(rest: &[u8]) -> (Self, mpsc::Receiver<()>) {
        let long = "x".repeat(PAST_THE_SOCKET);
        let mut lines = [
            json!({"jsonrpc": "2.0", "method": "notifications/long", "params": {"text": long}}),
            json!({"jsonrpc": "2.0", "method": "notifications/last"}),
        ]
        .map(|m| m.to_string() + "\n")
        .concat()
        .into_bytes();
        lines.extend(rest);
        let (told, ended) = mpsc::channel();
        let lines = Cursor::new(lines);
        (Self { lines, _told: told }, ended)
    }
}

impl io::Read for LastWords {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.lines.read(buf)
    }
}

impl io::BufRead for LastWords {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.lines.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.lines.consume(n);
    }
}

/// The proxy over `stdin`, to a spyc at `first`, with no jar.
fn proxy_over(dir: &Path, stdin: LastWords, first: UnixStream) -> anyhow::Result<()> {
    crate::state::with_state_root(dir, || {
        let nowhere = (None, None, None);
        crate::mcp::server::proxy_following(stdin, Vec::new(), first, nowhere, IO_TIMEOUT)
    })
}

/// The methods a spyc hears that reads nothing until the agent's input has
/// ended, on `rest`, and the proxy has taken both notifications; and how the
/// proxy ended.
fn heard_once_ended(rest: &[u8]) -> (Vec<Value>, anyhow::Result<()>) {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let (first, conn) = UnixStream::pair().unwrap();
    let (stdin, ended) = LastWords::then(rest);
    let log = dir.path().join("mcp.log");
    let spyc = std::thread::spawn(move || {
        assert!(ended.recv().is_err(), "nothing is sent on it");
        let mut patience = Patience::new("the proxy to take both notifications");
        while !std::fs::read_to_string(&log)
            .is_ok_and(|l| l.matches("proxy: stdin → socket").count() == 2)
        {
            patience.tick(|| "the proxy's log has fewer than two lines from the agent".to_string());
            std::thread::sleep(LOOK_AGAIN);
        }
        std::thread::sleep(BUSY);
        let mut reader = BufReader::new(conn);
        let mut heard = Vec::new();
        while let Ok(msg) = read_lsp_message(&mut reader) {
            let msg: Value = serde_json::from_str(&msg).expect("the proxy sends JSON");
            heard.push(msg["method"].clone());
        }
        heard
    });
    let proxy = proxy_over(dir.path(), stdin, first);
    (spyc.join().expect("the spyc ends"), proxy)
}

/// The agent's last two notifications, with no request waiting, then the end
/// of its input: the spyc hears both.
#[test]
fn a_notification_sent_just_before_the_agent_ends_its_input_reaches_the_spyc() {
    let (heard, proxy) = heard_once_ended(b"");
    proxy.expect("the proxy ends with its agent's input");
    assert_eq!(heard, ["notifications/long", "notifications/last"]);
}

/// The same when the agent's input fails, on a line that isn't UTF-8: the
/// proxy ends with the failure, and the spyc has heard what came before it.
#[test]
fn a_notification_sent_just_before_the_agents_input_fails_reaches_the_spyc() {
    let (heard, proxy) = heard_once_ended(b"\xff\n");
    assert!(proxy.is_err(), "premise: the agent's input failed");
    assert_eq!(heard, ["notifications/long", "notifications/last"]);
}

/// A spyc that reads nothing more, as one stopped, doesn't keep the proxy of
/// an agent that has gone.
#[test]
fn a_spyc_that_reads_nothing_doesnt_keep_the_proxy_of_an_agent_that_ended() {
    let dir = tempfile::Builder::new()
        .prefix("pf")
        .tempdir_in("/tmp")
        .unwrap();
    let (first, conn) = UnixStream::pair().unwrap();
    let (stdin, _ended) = LastWords::then(b"");
    let state = dir.path().to_path_buf();
    let proxy = std::thread::spawn(move || proxy_over(&state, stdin, first));
    let mut patience = Patience::new("the proxy to end");
    while !proxy.is_finished() {
        patience.tick(|| "the proxy waits on a spyc that reads nothing".to_string());
        std::thread::sleep(LOOK_AGAIN);
    }
    // Open and unread until here.
    drop(conn);
    let ended = proxy.join().expect("the proxy's thread ends");
    ended.expect("the proxy ends with its agent's input");
}
