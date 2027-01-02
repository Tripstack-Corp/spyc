//! A reader that never waits in a read.
//!
//! On macOS a read that waits as either side shuts the connection, or its peer
//! closes it, can miss that end and wait for good (#1998, #2582), where a
//! `poll` begun afterwards says it. So each read here follows a poll that found
//! something to read, and the poll is begun again every [`LOOK`], or every
//! [`IDLE_LOOK`] for a connection that idles for hours.

use std::io::Read;
use std::os::fd::AsFd;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

/// How long one poll waits: an end one missed is seen by the next.
const LOOK: Duration = Duration::from_secs(1);

/// Reads of the descriptor it holds, each made once there is something to
/// read: bytes, an end or an error.
pub struct Awaited<F>(pub F);

impl<F: AsFd> Read for Awaited<F> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while !crate::jar::ready(&self.0, PollFlags::IN, LOOK) {}
        Ok(rustix::io::read(&self.0, buf)?)
    }
}

/// How long one poll of an [`AwaitedIdle`] waits. Linux misses no end. On macOS
/// only reads were seen to miss one, so this bounds what a poll that did would
/// cost.
const IDLE_LOOK: Option<Timespec> = if cfg!(target_os = "macos") {
    Some(Timespec {
        tv_sec: 60,
        tv_nsec: 0,
    })
} else {
    None
};

/// [`Awaited`], for a connection that idles for hours, which wakes nobody: an
/// agent's, at both ends.
pub struct AwaitedIdle<F>(pub F);

impl<F: AsFd> Read for AwaitedIdle<F> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let mut fds = [PollFd::new(&self.0, PollFlags::IN)];
            match poll(&mut fds, IDLE_LOOK.as_ref()) {
                Ok(0) | Err(Errno::INTR) => {}
                // A poll that fails waits for nothing: the read says why.
                Ok(_) | Err(_) => break,
            }
        }
        Ok(rustix::io::read(&self.0, buf)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::os::fd::BorrowedFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A connection that counts the calls made on it.
    struct Counted(UnixStream, Arc<AtomicUsize>);

    impl AsFd for Counted {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0.as_fd()
        }
    }

    /// An agent's connection that says nothing wakes nobody, and what comes
    /// over it then is read.
    #[test]
    fn a_connection_that_idles_is_looked_at_once() {
        let (mut peer, ours) = UnixStream::pair().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut reader = AwaitedIdle(Counted(ours, Arc::clone(&calls)));
        let reading = std::thread::spawn(move || {
            let mut byte = [0];
            reader.read(&mut byte).map(|n| (n, byte))
        });
        crate::patience::until("the reader to wait", Duration::from_millis(1), || {
            calls.load(Ordering::SeqCst) > 0
        });
        std::thread::sleep(Duration::from_secs(3));
        let looks = calls.load(Ordering::SeqCst);
        peer.write_all(b"x").unwrap();
        let read = reading.join().unwrap().unwrap();
        assert_eq!(read, (1, *b"x"));
        assert_eq!(looks, 1, "looks in 3 s with nothing to read");
    }
}
