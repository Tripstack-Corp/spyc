//! The terminal's close, seen apart from crossterm (#2242). On macOS a closed
//! terminal reads as an end of file, which crossterm 0.29 reads again for
//! ever inside `event::poll` rather than report, so the input reader never
//! comes back to say so. A thread of its own waits on the terminal in a
//! kqueue, edge-triggered: it wakes as input arrives and at the end of file,
//! never at idle, and it reads nothing, so every key stays
//! crossterm's. It is macOS's, over kqueue; elsewhere spyc learns of the
//! close from a failed read, a refused frame or a `SIGHUP`.

use std::io;
use std::io::IsTerminal as _;
use std::net::Shutdown;
use std::os::fd::{AsFd as _, AsRawFd, FromRawFd as _, OwnedFd, RawFd};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::net::UnixStream;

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

/// Watch the terminal crossterm reads, standard input when it is one and
/// `/dev/tty` otherwise, calling `closed` once it closes.
pub fn watch(closed: impl FnOnce() + Send + 'static) -> io::Result<CloseWatch> {
    watch_fd(terminal_fd()?, closed)
}

/// A descriptor of the terminal crossterm reads, the watch's own.
fn terminal_fd() -> io::Result<OwnedFd> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return stdin.as_fd().try_clone_to_owned();
    }
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOCTTY)
        .open("/dev/tty")?;
    Ok(tty.into())
}

/// Watch `tty`, calling `closed` once it reads as its end of file.
fn watch_fd(tty: OwnedFd, closed: impl FnOnce() + Send + 'static) -> io::Result<CloseWatch> {
    let queue = new_queue()?;
    let (stop, stopped) = UnixStream::pair()?;
    register(&queue, &[tty.as_raw_fd(), stopped.as_raw_fd()])?;
    std::thread::Builder::new()
        .name("spyc-close-watch".to_string())
        .spawn(move || {
            if closes(&queue, &tty, &stopped) {
                closed();
            }
        })?;
    Ok(CloseWatch { stop })
}

fn new_queue() -> io::Result<OwnedFd> {
    // SAFETY: kqueue returns a new descriptor owned solely by its caller.
    let raw = unsafe { libc::kqueue() };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful kqueue returned a valid, uniquely owned descriptor.
    let queue = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: the descriptor is valid; F_SETFD changes only its inheritance flag.
    if unsafe { libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(queue)
}

/// Arm each of `fds` for reading, edge-triggered.
fn register(queue: &OwnedFd, fds: &[RawFd; 2]) -> io::Result<()> {
    let changes = fds.map(|fd| libc::kevent {
        ident: fd as libc::uintptr_t,
        filter: libc::EVFILT_READ,
        flags: libc::EV_ADD | libc::EV_CLEAR,
        fflags: 0,
        data: 0,
        udata: std::ptr::null_mut(),
    });
    // SAFETY: the queue and the armed descriptors are live. Two initialized
    // changes are supplied; no output events or timeout are dereferenced.
    let armed = unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            changes.as_ptr(),
            2,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    if armed < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Wait until `tty` reads as its end of file, true, or `stopped` does, or the
/// queue fails, false. A failed watch leaves the close to a refused frame or
/// a `SIGHUP`, as without one.
fn closes(queue: &OwnedFd, tty: &OwnedFd, stopped: &UnixStream) -> bool {
    loop {
        // SAFETY: zero is valid for every scalar/pointer field. kevent initializes
        // exactly the returned number of entries before they are inspected.
        let mut events: [libc::kevent; 2] = unsafe { std::mem::zeroed() };
        // SAFETY: the event buffer holds two entries and remains live for the
        // syscall. A null timeout blocks until a kernel event, never on a timer.
        let count = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                std::ptr::null(),
                0,
                events.as_mut_ptr(),
                2,
                std::ptr::null(),
            )
        };
        let Ok(count) = usize::try_from(count) else {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        };
        for event in &events[..count] {
            if event.ident == stopped.as_raw_fd() as libc::uintptr_t
                || event.flags & libc::EV_ERROR != 0
            {
                return false;
            }
            if event.ident == tty.as_raw_fd() as libc::uintptr_t && event.flags & libc::EV_EOF != 0
            {
                return true;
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
