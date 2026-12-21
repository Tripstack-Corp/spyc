//! The keys a test types into a program on a PTY of its own (#2361), written
//! through the test's own copy of the PTY master's descriptor. portable-pty's
//! `take_writer` gives a writer that, as it drops, writes a newline and the
//! terminal's end-of-file character (`^D`) into the terminal, and spyc reads
//! that `^D` as Detach when the drop comes while it still reads.

use std::io::Write;
use std::os::fd::{BorrowedFd, OwnedFd};

/// A copy of `master`'s descriptor, the caller's own, closed on exec so that
/// no process the test starts holds the master open.
pub fn own_copy(master: &dyn portable_pty::MasterPty) -> OwnedFd {
    let fd = master.as_raw_fd().expect("the PTY master's descriptor");
    // SAFETY: `fd` is the master's, open for as long as `master` is borrowed
    // here.
    rustix::io::fcntl_dupfd_cloexec(unsafe { BorrowedFd::borrow_raw(fd) }, 0)
        .expect("a copy of the PTY master's descriptor")
}

/// What types keys into `master`'s terminal: a plain file over
/// [`own_copy`], which writes nothing as it drops.
pub fn keys(master: &dyn portable_pty::MasterPty) -> Box<dyn Write + Send> {
    Box::new(std::fs::File::from(own_copy(master)))
}
