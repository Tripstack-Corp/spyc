//! Whether a call the proxy lost with its connection may go to the spyc it
//! reaches next (#1989). A spyc that read a call may be running it when the
//! connection ends, or have run it, and a call sent to it again runs twice: a
//! second worktree, a second scope claim. So a call is sent again only to a
//! spyc that can't have read it, another process than the one it was sent
//! to, told by its pid and, for a pid used again, by its start. To the same
//! spyc, or one that can't be told from it, the agent hears that the call's
//! outcome is unknown, as it does for a call sent nowhere again: no spyc took
//! the pane back in its wait, the proxy has no jar to follow, or the call was
//! lost a second time after a follow. No clock decides it.

use std::os::unix::net::UnixStream;

use crate::proc_group::{Exact, exact_same};

/// The spyc at the other end of a connection: its pid, as the kernel
/// recorded it when the connection was made, and its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SpycId {
    pid: u32,
    start: Exact,
}

impl SpycId {
    /// The spyc `stream` is connected to; `None` when its pid can't be read
    /// (a peer in another pid namespace reads as 0).
    pub(super) fn of(stream: &UnixStream) -> Option<Self> {
        #[cfg(test)]
        if let Some(id) = test_seam::named(stream) {
            return Some(id);
        }
        let pid = spyc_jar::jar::peer_pid(stream)
            .ok()
            .filter(|pid| *pid != 0)?;
        Some(Self {
            pid,
            start: crate::proc_group::read_of(pid).exact,
        })
    }
}

/// What the agent hears for a call the proxy won't send again: `lost`, how
/// its spyc went, and that the call's outcome is unknown.
pub(super) fn outcome_unknown(lost: &str) -> String {
    format!(
        "{lost}, so whether the call took effect is unknown: check before trying it again \
         (list_worktrees and list_scopes show what it made)"
    )
}

/// The jar led back to the same spyc, or one that can't be told from it.
pub(super) const SAME_SPYC: &str =
    "spyc's connection ended during this call and the same spyc still runs";
/// No spyc took the pane back within the call's wait.
pub(super) const NO_SPYC: &str =
    "spyc's connection ended during this call and no spyc took this pane back in time";
/// The proxy has no jar to follow, or the call was sent after a follow.
pub(super) const ENDED: &str = "spyc's connection ended during this call";

/// Whether a call sent to `sent_to` may be sent to `now`: only when they
/// are two processes, by their pids or, for one pid, by their starts. One
/// that can't be told, either unread or a start unread, is the same.
pub(super) fn another(sent_to: Option<SpycId>, now: Option<SpycId>) -> bool {
    let (Some(sent_to), Some(now)) = (sent_to, now) else {
        return false;
    };
    sent_to.pid != now.pid || exact_same(sent_to.start, now.start) == Some(false)
}

/// Tests name the spyc a stand-in's socket is, since every stand-in runs in
/// the test's own process.
#[cfg(test)]
pub(super) mod test_seam {
    use std::cell::RefCell;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};

    use super::SpycId;

    thread_local! {
        static NAMED: RefCell<Vec<(PathBuf, SpycId)>> = const { RefCell::new(Vec::new()) };
    }

    /// Have the stand-in listening at `socket` count, on this thread, as a
    /// spyc of its own, another process than the test's.
    pub(in crate::mcp) fn another_process_at(socket: &Path) {
        let id = SpycId {
            pid: u32::MAX,
            start: crate::proc_group::Exact::NONE,
        };
        NAMED.with(|named| named.borrow_mut().push((socket.to_path_buf(), id)));
    }

    pub(super) fn named(stream: &UnixStream) -> Option<SpycId> {
        let peer = stream.peer_addr().ok()?;
        let path = peer.as_pathname()?;
        NAMED.with(|named| {
            named
                .borrow()
                .iter()
                .find(|(socket, _)| socket == path)
                .map(|(_, id)| *id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(pid: u32, start_us: Option<u64>) -> SpycId {
        SpycId {
            pid,
            start: Exact {
                start_us,
                ..Exact::NONE
            },
        }
    }

    #[test]
    fn a_call_goes_again_only_to_another_process() {
        let may = |a, b| another(Some(a), Some(b));
        // Another pid is another process, whatever is read of its start.
        assert!(may(id(10, Some(1)), id(11, Some(1))));
        assert!(may(id(10, None), id(11, None)));
        // A pid used again by a process that started later.
        assert!(may(id(10, Some(1)), id(10, Some(2))));
        // The same process.
        assert!(!may(id(10, Some(1)), id(10, Some(1))));
        // One pid, a start unread: it can't be told from the same process.
        assert!(!may(id(10, None), id(10, Some(2))));
        assert!(!may(id(10, Some(1)), id(10, None)));
        // A spyc whose pid wasn't read, either side.
        assert!(!another(None, Some(id(11, Some(1)))));
        assert!(!another(Some(id(10, Some(1))), None));
        assert!(!another(None, None));
    }

    /// The spyc a connection reaches is read from the connection itself: a
    /// listener of this process's is this process, its start read whole.
    #[test]
    fn a_connection_names_the_process_listening_at_its_other_end() {
        let dir = tempfile::Builder::new()
            .prefix("rs")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = dir.path().join("spyc.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let stream = UnixStream::connect(&socket).unwrap();
        let read = SpycId::of(&stream).expect("the peer's pid is read");
        assert_eq!(read.pid, std::process::id());
        assert!(read.start.is_whole(), "its start wasn't read: {read:?}");
        assert_eq!(
            read.start,
            crate::proc_group::read_of(std::process::id()).exact
        );
    }

    /// The spyc a connection reaches is the process listening at its other
    /// end, never the proxy's own: a listener in another process.
    #[cfg(unix)]
    #[test]
    fn a_connection_names_a_listener_in_another_process() {
        use crate::fork_lock::Fork as _;
        use std::io::BufRead as _;
        use std::process::{Command, Stdio};
        let dir = tempfile::Builder::new()
            .prefix("rs")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = dir.path().join("spyc.sock");
        // It listens, says so, and ends when its input does, so with the test.
        let mut listener = Command::new("python3")
            .args([
                "-I",
                "-c",
                "import socket,sys\ns=socket.socket(socket.AF_UNIX)\ns.bind(sys.argv[1])\ns.listen(4)\nprint('ready',flush=True)\nsys.stdin.read()",
            ])
            .arg(&socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .fork_spawn()
            .expect("python3 runs");
        let mut said = String::new();
        std::io::BufReader::new(listener.stdout.take().expect("its output"))
            .read_line(&mut said)
            .expect("the listener's first line");
        assert_eq!(said.trim(), "ready", "premise: the listener listens");
        let stream = UnixStream::connect(&socket).expect("a connection to the listener");
        let read = SpycId::of(&stream);
        let start = crate::proc_group::read_of(listener.id()).exact;
        drop(listener.stdin.take());
        let _ = listener.wait();
        let read = read.expect("the peer's pid is read");
        assert_eq!(
            read.pid,
            listener.id(),
            "not the listener's pid (this process is {})",
            std::process::id()
        );
        assert!(read.start.is_whole(), "its start wasn't read: {read:?}");
        assert_eq!(read.start, start);
    }
}
