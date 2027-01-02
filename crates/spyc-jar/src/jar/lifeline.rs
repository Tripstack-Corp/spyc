//! A debug build's tie to the test that started it. `SPYC_JAR_TEST_LIFELINE`
//! names a FIFO the test's process opened before it started the jar and
//! holds open for as long as it lives. Once nothing holds it, the test having
//! gone however it went (a `SIGKILL` included, which runs no drop), the jar
//! ends its program as a closed terminal would and goes. So does a jar whose
//! FIFO nothing held when it looked, or that it can't open or read: a test
//! that names a lifeline wants its jar tied, and a tie the jar can't keep
//! would leave it running for ever. A program that is stopped is killed at
//! once instead, with all its group: what ignores the hangup there would
//! stand still for good. A test whose jar must outlive it leaves the variable
//! unset, or empty; a release build reads no environment for it.
//!
//! The FIFO is opened as the jar starts, before any of its threads begins
//! its work ([`tie`]), and only read on a thread of its own ([`watch`]): a
//! test that takes every descriptor a jar has to spare once it is welcomed
//! would otherwise leave none for a tie opened after, and the jar would end
//! (#2097).

use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;

use super::Shared;

/// The variable naming the FIFO.
const VAR: &str = "SPYC_JAR_TEST_LIFELINE";

/// The lifeline a test asked for, as the jar's start found it.
pub(super) enum Tie {
    /// No test asked for one.
    Untied,
    /// The FIFO, open.
    Held(OwnedFd),
    /// The FIFO couldn't be opened: the jar ends.
    Lost,
}

/// Open the lifeline the test asked for, if it asked.
pub(super) fn tie() -> Tie {
    let Some(path) = crate::knobs::var_os(VAR).filter(|v| !v.is_empty()) else {
        return Tie::Untied;
    };
    open(Path::new(&path)).map_or(Tie::Lost, Tie::Held)
}

/// Watch `tie` on a thread of its own: the jar ends once its test has gone,
/// at once when the FIFO couldn't be opened.
pub(super) fn watch(shared: &Arc<Shared>, tie: Tie) {
    if matches!(tie, Tie::Untied) {
        return;
    }
    let shared = Arc::clone(shared);
    let _ = crate::threads::start("jar-lifeline", move || {
        if let Tie::Held(fifo) = &tie {
            its_test_went(fifo);
        }
        super::life::kill_if_stopped(&shared);
        super::life::end_program(&shared);
        super::end::end(&shared.cfg.socket, 1, "the test that started it has gone");
    });
}

/// How often the FIFO is looked at on macOS.
const LOOK: Duration = Duration::from_millis(200);

/// The FIFO at `path`, opened without waiting for a writer and then, but on
/// macOS, made blocking, or `None` when it can't be.
fn open(path: &Path) -> Option<OwnedFd> {
    let fifo = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    if cfg!(not(target_os = "macos")) {
        let flags = rustix::fs::fcntl_getfl(&fifo).ok()?;
        rustix::fs::fcntl_setfl(&fifo, flags.difference(OFlags::NONBLOCK)).ok()?;
    }
    Some(fifo)
}

/// Return once nothing holds `fifo` open for writing, or it can't be read.
/// A FIFO's read returns its end once no writer holds it, whether one ever
/// did. On Linux the read waits for that. On macOS it doesn't, and is made
/// again every [`LOOK`]: of the reads that wait on one FIFO, and a test run's
/// jars all share one, macOS wakes about one at its end, and the other jars
/// would outlive their test. No poll waits on it: macOS's `poll` and `kqueue`
/// report nothing when a FIFO's last writer goes, and Linux reports no hangup
/// for a writer that was never there.
fn its_test_went(fifo: &OwnedFd) {
    let mut buf = [0u8; 64];
    loop {
        match rustix::io::read(fifo, &mut buf) {
            Ok(0) => return,
            Ok(_) | Err(Errno::INTR) => {}
            // Still held.
            Err(Errno::AGAIN) => std::thread::sleep(LOOK),
            Err(_) => return,
        }
    }
}
