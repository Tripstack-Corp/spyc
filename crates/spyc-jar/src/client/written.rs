//! A client's writes to its jar, and the end of them: how far a write got as
//! its connection ended, which macOS and Linux say differently, and the
//! shutdown that ends one in hand.

use std::io;
use std::os::unix::net::UnixStream;

use crate::proto;

/// End `sock` both ways. macOS refuses that (`ENOTCONN`) once the peer has shut
/// its writing half, and leaves the writing half open here, a write blocked on
/// it blocked still: shut alone, it ends at once.
pub(super) fn shut(sock: &UnixStream) {
    if sock.shutdown(std::net::Shutdown::Both).is_err() {
        let _ = sock.shutdown(std::net::Shutdown::Write);
    }
}

/// Write `bytes`, frames of `lens` bytes each, and say how many went, fewer
/// once a write fails, and whether an `Input` frame among those that didn't
/// may have gone whole.
///
/// On Linux a write that fails has sent nothing. macOS fails one that the
/// connection's end cut off without saying how much of it went, only that its
/// last byte didn't. So there the bytes ahead of an `Input`'s last go in a
/// write of their own, which a failure shows never took the frame whole. Its
/// last byte goes with the frames behind it, so a client stopped just after
/// the frame has still sent the ping that asks for its answer (#2608).
pub(super) fn write_counted(mut sock: &UnixStream, bytes: &[u8], lens: &[usize]) -> (usize, bool) {
    use std::io::Write as _;
    let mut last_bytes = Vec::new();
    if cfg!(not(target_os = "linux")) {
        let mut start = 0;
        for len in lens {
            if proto::is_input(bytes[start + 4]) {
                last_bytes.push(start + len - 1);
            }
            start += len;
        }
    }
    let mut wrote = 0;
    while wrote < bytes.len() {
        let next = last_bytes.iter().find(|last| **last > wrote);
        let to = next.copied().unwrap_or(bytes.len());
        match sock.write(&bytes[wrote..to]) {
            Ok(n) if n > 0 => wrote += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            _ => {
                let unsure = last_bytes
                    .iter()
                    .any(|last| wrote <= *last && last + 1 < to);
                return (wrote, unsure);
            }
        }
    }
    (wrote, false)
}
