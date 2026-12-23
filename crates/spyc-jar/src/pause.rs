//! Debug-only pause points, for a test that needs a jar stopped between two
//! of its steps to look at it there.
//!
//! A debug build stops at a point named in `SPYC_JAR_PAUSE`
//! (comma-separated), once per process, when the test has made a FIFO named
//! after it in `SPYC_JAR_PAUSE_DIR`. The jar opens the FIFO to read, which
//! waits until the test opens it to write: the test's open returning says the
//! jar is at the point. The jar then reads one byte, which the test, having
//! looked, writes as it closes its end; or the end, which comes once every
//! copy of that end has closed. Only the byte doesn't wait on a copy: a
//! process the test started while its end was open holds one until it
//! execs, which on macOS waits on the system's scan of a binary just copied,
//! minutes on a loaded machine (#2246): a test holds a point with a `Gate`
//! (`test-support`), which writes the byte as it drops. No clock ends the
//! pause. A release build reads no environment for it.
//!
//! A point the jar may reach with no descriptor to spare (`accept-full`)
//! can't open a FIFO there: for it the test makes two, `<name>.at` and
//! `<name>.go`, which the jar opens as it starts ([`prepare`]), both to read
//! and write so neither waits. At the point it writes a byte to `.at`, which
//! the test reads, and reads one from `.go`, which the test writes to let it
//! go.
//!
//! spyc's pause points are the same mechanism ([`at_in`]) asked for by
//! variables of its own ([`SPYC`]), which a spyc passes on to nothing it
//! starts; the jar's ([`JAR`]) a spyc hands its jars (`crate::knobs`).
//!
//! Every point is also a fault point: `SPYC_JAR_PANIC_AT` names one where a
//! debug build panics, once per process: the first time it is reached, or
//! the `n`th for `<name>#<n>` (the parked validation is `validating#2`).
//!
//! A fault of another kind is macOS's on Linux: while `SPYC_JAR_TIMEOUT_FAULT`
//! is `peer-closed`, a debug build's client is refused a timeout on a socket
//! whose peer has closed ([`refuses_timeout`]).

/// The FIFOs of points that can't open theirs when they are reached.
#[cfg(debug_assertions)]
static PREPARED: std::sync::Mutex<Vec<(String, std::fs::File, std::fs::File)>> =
    std::sync::Mutex::new(Vec::new());

/// Open the `.at` and `.go` FIFOs a test made for the points it asks for.
#[cfg(debug_assertions)]
pub(crate) fn prepare() {
    use std::sync::PoisonError;
    let asked = crate::knobs::var(JAR.points).unwrap_or_default();
    let Some(dir) = crate::knobs::var_os(JAR.dir) else {
        return;
    };
    let open = |p: std::path::PathBuf| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(p)
            .ok()
    };
    for name in asked.split(',').map(str::trim) {
        let dir = std::path::Path::new(&dir);
        if let (Some(at), Some(go)) = (
            open(dir.join(format!("{name}.at"))),
            open(dir.join(format!("{name}.go"))),
        ) {
            PREPARED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((name.to_string(), at, go));
        }
    }
}

#[cfg(not(debug_assertions))]
pub(crate) const fn prepare() {}

/// Panic at the point `name`, once per process, when a debug build's
/// `SPYC_JAR_PANIC_AT` names it (`<name>` or `<name>#<n>`, the `n`th time
/// it is reached): a test's fault point, every pause point being one.
#[cfg(debug_assertions)]
fn panic_if_asked(name: &'static str) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static REACHED: AtomicUsize = AtomicUsize::new(0);
    let Ok(asked) = crate::knobs::var("SPYC_JAR_PANIC_AT") else {
        return;
    };
    let (point, nth) = asked
        .split_once('#')
        .map_or((asked.as_str(), 1), |(p, n)| (p, n.parse().unwrap_or(1)));
    assert!(
        !(point == name && REACHED.fetch_add(1, Ordering::SeqCst) + 1 == nth),
        "a panic at {name}, as SPYC_JAR_PANIC_AT asks"
    );
}

/// Stop at the jar's pause point `name` when a debug build is asked to.
#[cfg(debug_assertions)]
pub(crate) fn at(name: &'static str) {
    use std::io::{Read, Write};
    panic_if_asked(name);
    let prepared = {
        let mut all = PREPARED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        all.iter()
            .position(|(n, ..)| n == name)
            .map(|i| all.remove(i))
    };
    if let Some((_, mut at, mut go)) = prepared {
        let _ = at.write_all(b"!");
        let _ = go.read_exact(&mut [0u8; 1]);
        return;
    }
    at_in(&JAR, name);
}

/// The variables that ask a process for its pause points: the points'
/// names (comma-separated), and the directory of their FIFOs.
#[cfg(debug_assertions)]
pub struct Vars {
    pub points: &'static str,
    pub dir: &'static str,
}

/// The jar's, which a spyc hands the jars it starts.
#[cfg(debug_assertions)]
pub const JAR: Vars = Vars {
    points: "SPYC_JAR_PAUSE",
    dir: "SPYC_JAR_PAUSE_DIR",
};

/// spyc's own, which it passes on to nothing it starts.
#[cfg(debug_assertions)]
pub const SPYC: Vars = Vars {
    points: "SPYC_PAUSE",
    dir: "SPYC_PAUSE_DIR",
};

/// Stop at the pause point `name`, once per process, when `vars` ask for
/// it and the test has made its FIFO.
#[cfg(debug_assertions)]
pub fn at_in(vars: &Vars, name: &'static str) {
    use std::os::unix::fs::FileTypeExt;
    use std::sync::{Mutex, PoisonError};
    static PASSED: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    let asked = crate::knobs::var(vars.points).unwrap_or_default();
    if !asked.split(',').any(|n| n.trim() == name) {
        return;
    }
    let Some(dir) = crate::knobs::var_os(vars.dir) else {
        return;
    };
    let fifo = std::path::Path::new(&dir).join(name);
    if !std::fs::metadata(&fifo).is_ok_and(|m| m.file_type().is_fifo()) {
        return;
    }
    {
        // Only a stop counts: a test may make the FIFO once the point has
        // been passed, for the next time.
        let mut passed = PASSED.lock().unwrap_or_else(PoisonError::into_inner);
        if passed.contains(&name) {
            return;
        }
        passed.push(name);
    }
    if let Ok(mut test) = std::fs::File::open(&fifo) {
        use std::io::Read;
        // The test's byte, or the end once every write end has closed.
        let _ = test.read_exact(&mut [0u8; 1]);
    }
}

#[cfg(not(debug_assertions))]
pub(crate) const fn at(_: &'static str) {}

/// A test's end of a pause point's FIFO, open to write, which holds the
/// spyc or jar reading it at the point while it lives.
///
/// Every test crate's one copy, behind the `test-support` feature. Dropped,
/// it writes the byte [`at_in`] goes on at before it closes, so the point
/// never waits on a copy of this end that a process started while it was
/// open still holds (#2246).
#[cfg(any(test, feature = "test-support"))]
pub struct Gate(std::fs::File);

#[cfg(any(test, feature = "test-support"))]
impl Gate {
    /// Open `fifo` to write: returns once a process stands at its point,
    /// with the FIFO open to read.
    ///
    /// # Errors
    ///
    /// The open's error.
    pub fn open(fifo: &std::path::Path) -> std::io::Result<Self> {
        std::fs::OpenOptions::new().write(true).open(fifo).map(Self)
    }

    /// Open `fifo` to write without waiting: `ENXIO` while no process
    /// stands at its point.
    ///
    /// # Errors
    ///
    /// The open's error, `ENXIO` while no process has the FIFO open to
    /// read.
    pub fn open_now(fifo: &std::path::Path) -> std::io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
            .open(fifo)
            .map(Self)
    }

    /// The end itself, for a test that hands a process a copy of it.
    #[must_use]
    pub const fn file(&self) -> &std::fs::File {
        &self.0
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Drop for Gate {
    fn drop(&mut self) {
        use std::io::Write as _;
        // A process killed at the point reads nothing: no one to tell.
        let _ = self.0.write_all(b"!");
    }
}

/// Stop at the pause point `name` while the test has its FIFO made: a
/// point the jar passes before the test wants it (an owner leaving at a
/// `^d`, before the one at an `:attach`) passes freely. Each time it is
/// reached then, the jar waits for one byte the test writes to the FIFO.
/// It opens the FIFO to read and write, so the open never waits: a test
/// that writes several jars' bytes at once can't leave one waiting on an
/// open it missed.
#[cfg(debug_assertions)]
pub(crate) fn at_once_ready(name: &'static str) {
    use std::io::Read;
    use std::os::unix::fs::FileTypeExt;
    let asked = crate::knobs::var(JAR.points).unwrap_or_default();
    if !asked.split(',').any(|n| n.trim() == name) {
        return;
    }
    let Some(dir) = crate::knobs::var_os(JAR.dir) else {
        return;
    };
    let Ok(mut fifo) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(std::path::Path::new(&dir).join(name))
    else {
        return;
    };
    if fifo.metadata().is_ok_and(|m| m.file_type().is_fifo()) {
        let _ = fifo.read_exact(&mut [0u8; 1]);
    }
}

#[cfg(not(debug_assertions))]
pub(crate) const fn at_once_ready(_: &'static str) {}

/// Whether a timeout set on `sock` is refused here as macOS refuses it, with
/// `EINVAL`, where Linux takes it: in a debug build whose
/// `SPYC_JAR_TIMEOUT_FAULT` is `peer-closed`, once `sock`'s peer has closed.
#[cfg(debug_assertions)]
pub(crate) fn refuses_timeout(sock: &std::os::unix::net::UnixStream) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    if crate::knobs::var("SPYC_JAR_TIMEOUT_FAULT").as_deref() != Ok("peer-closed") {
        return false;
    }
    let mut fds = [PollFd::new(sock, PollFlags::IN)];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    poll(&mut fds, Some(&now)).is_ok_and(|n| n > 0) && fds[0].revents().contains(PollFlags::HUP)
}

#[cfg(not(debug_assertions))]
pub(crate) const fn refuses_timeout(_: &std::os::unix::net::UnixStream) -> bool {
    false
}
