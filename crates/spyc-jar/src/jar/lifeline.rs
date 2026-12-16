//! A debug build's tie to the test that started it. `SPYC_JAR_TEST_LIFELINE`
//! names a FIFO the test's process opened before it started the jar and
//! holds open for as long as it lives. Once nothing holds it, the test having
//! gone however it went (a `SIGKILL` included, which runs no drop), the jar
//! ends its program as a closed terminal would and goes. So does a jar whose
//! FIFO nothing held when it looked, or that it can't open or read: a test
//! that names a lifeline wants its jar tied, and a tie the jar can't keep
//! would leave it running for ever. A test whose jar must outlive it leaves
//! the variable unset, or empty; a release build reads no environment for
//! it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;

use super::Shared;

/// The variable naming the FIFO.
const VAR: &str = "SPYC_JAR_TEST_LIFELINE";

/// Tie the jar to the test that started it, when the test asked.
pub(super) fn watch(shared: &Arc<Shared>) {
    let Some(path) = crate::knobs::var_os(VAR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        return;
    };
    let shared = Arc::clone(shared);
    let _ = crate::threads::start("jar-lifeline", move || {
        its_test_went(&path);
        super::life::end_program(&shared);
        super::end::end(&shared.cfg.socket, 1, "the test that started it has gone");
    });
}

/// Return once nothing holds the FIFO at `path` open for writing, or it
/// can't be opened or read. It is opened without waiting for a writer, then
/// read blocking: a FIFO's read returns its end once no writer holds it,
/// whether one ever did. No poll waits on it: macOS's `poll` and `kqueue`
/// report nothing when a FIFO's last writer goes, and Linux reports no
/// hangup for a writer that was never there.
fn its_test_went(path: &Path) {
    let Ok(fifo) = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) else {
        return;
    };
    let Ok(flags) = rustix::fs::fcntl_getfl(&fifo) else {
        return;
    };
    if rustix::fs::fcntl_setfl(&fifo, flags.difference(OFlags::NONBLOCK)).is_err() {
        return;
    }
    let mut buf = [0u8; 64];
    loop {
        match rustix::io::read(&fifo, &mut buf) {
            Ok(0) => return,
            Ok(_) | Err(Errno::INTR) => {}
            Err(_) => return,
        }
    }
}
