//! The terminal's close, seen apart from crossterm (#2242). On macOS and on
//! Linux a closed terminal reads as an end of file, which crossterm 0.29
//! reads again for ever inside `event::poll` rather than report, so the
//! input reader never comes back to say so. A thread of its own waits on the
//! terminal with no timeout, never waking at idle, and reads nothing, so
//! every key stays crossterm's. Each system has its own back end, both over
//! rustix:
//!
//! - macOS: a kqueue, edge-triggered, which wakes as input arrives and at the
//!   end of file. macOS's `poll` can't serve: asked for `POLLHUP` alone, it
//!   misses the close once input has come during the wait, and asked for no
//!   events, it never wakes.
//! - Linux: `poll` asking for no events, which wakes only on a hangup or an
//!   error, as those are always reported.

use std::io;
use std::io::IsTerminal as _;
use std::net::Shutdown;
use std::os::fd::{AsFd as _, OwnedFd};
use std::os::unix::net::UnixStream;

use back::Watching;

/// A watch on the terminal for its close, which ends when it drops.
pub struct CloseWatch {
    stop: UnixStream,
}

impl Drop for CloseWatch {
    fn drop(&mut self) {
        // The socket's end of file wakes the watch, which returns: no join.
        let _ = self.stop.shutdown(Shutdown::Both);
    }
}

/// Watch the terminal crossterm reads, standard input, calling `closed` once
/// it closes. With no terminal on standard input there is no watch, on Linux
/// as on macOS: crossterm then reads `/dev/tty`, which macOS's kqueue
/// refuses, so there spyc never reads a key, and never idles on a terminal
/// that could close under it. On Linux crossterm reads keys from
/// `/dev/tty`, and that terminal's close is left to a refused frame or a
/// `SIGHUP`.
pub fn watch(closed: impl FnOnce() + Send + 'static) -> io::Result<CloseWatch> {
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return Err(io::Error::other("standard input is not a terminal"));
    }
    watch_fd(stdin.as_fd().try_clone_to_owned()?, closed)
}

/// Watch `tty`, calling `closed` once it reads as its end of file.
fn watch_fd(tty: OwnedFd, closed: impl FnOnce() + Send + 'static) -> io::Result<CloseWatch> {
    let (stop, stopped) = UnixStream::pair()?;
    let watching = Watching::new(tty, stopped)?;
    std::thread::Builder::new()
        .name("spyc-close-watch".to_string())
        .spawn(move || {
            if watching.closes() {
                closed();
            }
        })?;
    Ok(CloseWatch { stop })
}

/// macOS's back end: a kqueue.
#[cfg(target_os = "macos")]
mod back {
    use std::io;
    use std::os::fd::{AsRawFd as _, OwnedFd};
    use std::os::unix::net::UnixStream;

    use rustix::buffer::{Buffer, spare_capacity};
    use rustix::event::kqueue::{self, Event, EventFilter, EventFlags};
    use rustix::io::{Errno, FdFlags};

    /// A kqueue, with the two descriptors it watches, owned beside it so they
    /// stay open as long as it does.
    pub(super) struct Watching {
        // First, so that it closes first: fields drop in order.
        queue: OwnedFd,
        tty: OwnedFd,
        stopped: UnixStream,
    }

    impl Watching {
        /// A new kqueue watching `tty` and `stopped` for reading, edge-triggered.
        pub(super) fn new(tty: OwnedFd, stopped: UnixStream) -> io::Result<Self> {
            let queue = kqueue::kqueue()?;
            rustix::io::fcntl_setfd(&queue, FdFlags::CLOEXEC)?;
            let watching = Self {
                queue,
                tty,
                stopped,
            };
            let armed = |fd| {
                Event::new(
                    EventFilter::Read(fd),
                    EventFlags::ADD | EventFlags::CLEAR,
                    std::ptr::null_mut(),
                )
            };
            let changes = [
                armed(watching.tty.as_raw_fd()),
                armed(watching.stopped.as_raw_fd()),
            ];
            // With no room for an event, this arms them and never waits.
            watching.kevent(&changes, &mut [] as &mut [Event])?;
            Ok(watching)
        }

        /// Make `changes`, then, if `events` has room, wait with no timeout for
        /// events to fill it.
        fn kevent(&self, changes: &[Event], events: impl Buffer<Event>) -> rustix::io::Result<()> {
            // SAFETY: rustix asks that every descriptor an event names stays open
            // as long as the queue does. The queue only ever watches `tty` and
            // `stopped`, which `self` owns beside it and closes after it.
            unsafe { kqueue::kevent(&self.queue, changes, events, None) }?;
            Ok(())
        }

        /// Wait until `tty` reads as its end of file, true, or `stopped` does, or
        /// the queue fails, false. A failed watch leaves the close to a refused
        /// frame or a `SIGHUP`, as without one.
        pub(super) fn closes(&self) -> bool {
            let mut events = Vec::with_capacity(2);
            loop {
                events.clear();
                // Its capacity is the room: a `&mut Vec` offers its length.
                match self.kevent(&[], spare_capacity(&mut events)) {
                    Ok(()) => {}
                    Err(Errno::INTR) => continue,
                    Err(_) => return false,
                }
                for event in &events {
                    if event.flags().contains(EventFlags::ERROR) {
                        return false;
                    }
                    match event.filter() {
                        EventFilter::Read(fd) if fd == self.stopped.as_raw_fd() => return false,
                        EventFilter::Read(fd)
                            if fd == self.tty.as_raw_fd()
                                && event.flags().contains(EventFlags::EOF) =>
                        {
                            return true;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

/// Linux's back end: `poll`, asking for no events.
#[cfg(target_os = "linux")]
mod back {
    use std::io;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    use rustix::event::{PollFd, PollFlags, poll};
    use rustix::io::Errno;

    /// The two descriptors the watch waits on.
    pub(super) struct Watching {
        tty: OwnedFd,
        stopped: UnixStream,
    }

    impl Watching {
        #[allow(clippy::unnecessary_wraps)] // macOS's `new` can fail.
        pub(super) const fn new(tty: OwnedFd, stopped: UnixStream) -> io::Result<Self> {
            Ok(Self { tty, stopped })
        }

        /// Wait until `tty` hangs up, true, or `stopped` reads as its end of
        /// file, or the wait fails, false. `tty` asks for no events, so input
        /// never wakes the wait: a hangup or an error comes unasked. An error
        /// with no hangup leaves the close to a refused frame or a `SIGHUP`,
        /// as without a watch.
        pub(super) fn closes(&self) -> bool {
            loop {
                let mut fds = [
                    PollFd::new(&self.tty, PollFlags::empty()),
                    PollFd::new(&self.stopped, PollFlags::IN),
                ];
                match poll(&mut fds, None) {
                    Ok(_) => {}
                    Err(Errno::INTR) => continue,
                    Err(_) => return false,
                }
                let [tty, stopped] = fds.map(|fd| fd.revents());
                if !stopped.is_empty() {
                    return false;
                }
                if tty.contains(PollFlags::HUP) {
                    return true;
                }
                if !tty.is_empty() {
                    return false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::fs::{Mode, OFlags};
    use rustix::pty::OpenptFlags;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    /// A pty: its master, which plays the terminal's window, and its slave,
    /// the terminal spyc reads.
    fn pty() -> (OwnedFd, OwnedFd) {
        let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        rustix::pty::grantpt(&master).unwrap();
        rustix::pty::unlockpt(&master).unwrap();
        let name = rustix::pty::ptsname(&master, Vec::new()).unwrap();
        let slave = rustix::fs::open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        (master, slave)
    }

    /// A terminal under watch: its master, and what the watch tells.
    struct Watched {
        master: Option<OwnedFd>,
        slave: OwnedFd,
        /// Set as the master closes.
        closed: Arc<AtomicBool>,
        /// Whether the master had closed, sent as the watch tells.
        told: mpsc::Receiver<bool>,
        watch: Option<CloseWatch>,
    }

    impl Watched {
        /// A pty whose slave is watched, its master closed first if `closed`.
        fn new(closed: bool) -> Self {
            let (master, slave) = pty();
            let mut watched = Self {
                master: Some(master),
                slave,
                closed: Arc::new(AtomicBool::new(false)),
                told: mpsc::channel().1,
                watch: None,
            };
            if closed {
                watched.close();
            }
            let (tx, told) = mpsc::channel();
            let at_close = Arc::clone(&watched.closed);
            watched.watch = Some(
                watch_fd(watched.slave.try_clone().unwrap(), move || {
                    let _ = tx.send(at_close.load(Ordering::Acquire));
                })
                .unwrap(),
            );
            watched.told = told;
            watched
        }

        /// Type `keys` at the terminal, in its first mode, canonical: a `^D`
        /// ends a line, and on a line of its own reads as an end of file.
        fn type_keys(&self, keys: &[u8]) {
            let master = self.master.as_ref().expect("an open master");
            rustix::io::write(master, keys).unwrap();
        }

        /// Close the master, as a user closes the terminal's window.
        fn close(&mut self) {
            self.closed.store(true, Ordering::Release);
            self.master = None;
        }

        /// What the watch told, waited for: whether the master had closed
        /// by then, or `None` once its callback is dropped untold. The hang
        /// guard bounds the wait, never a verdict.
        fn told(&self) -> Option<bool> {
            let mut patience = crate::patience::Patience::new("the watch tells or ends");
            loop {
                match self.told.recv_timeout(Duration::from_millis(50)) {
                    Ok(closed) => return Some(closed),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                    Err(mpsc::RecvTimeoutError::Timeout) => patience.tick(String::new),
                }
            }
        }
    }

    #[test]
    fn a_terminal_closed_once_its_input_is_read_is_told() {
        let mut t = Watched::new(false);
        t.type_keys(b"k\x04\x04");
        let mut line = [0u8; 8];
        let n = rustix::io::read(&t.slave, &mut line).unwrap();
        assert_eq!(&line[..n], b"k");
        // A `^D` read as an end of file, the terminal still open.
        assert_eq!(rustix::io::read(&t.slave, &mut line).unwrap(), 0);
        t.close();
        assert_eq!(t.told(), Some(true), "told of a close at a key");
    }

    #[test]
    fn a_terminal_closed_with_its_input_unread_is_told() {
        let mut t = Watched::new(false);
        t.type_keys(b"k\x04");
        t.close();
        assert_eq!(t.told(), Some(true), "told of a close at a key");
    }

    #[test]
    fn a_terminal_closed_before_the_watch_starts_is_told() {
        let t = Watched::new(true);
        assert_eq!(t.told(), Some(true));
    }

    #[test]
    fn a_watch_dropped_with_its_terminal_open_never_tells() {
        let mut t = Watched::new(false);
        t.type_keys(b"k\x04");
        t.watch = None;
        assert_eq!(t.told(), None, "a stopped watch told of a close");
    }
}
