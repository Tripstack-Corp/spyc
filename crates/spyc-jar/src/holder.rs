//! `spyc-jar hold-handover`, the holder: a child of the jar that keeps an
//! upgrade's sockets alive across its `exec` (step 3 of [`crate::upgrade`]),
//! the blob's framing it and a new image share, and how the jar writes to
//! one and reads how one went.

use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};

use crate::handover;
use crate::upgrade::HOLDER_BUSY;

/// The largest blob a holder or a new image takes.
const MAX_BLOB: u64 = 1 << 30;
/// How often a holder looks for the jar's process to have gone. It paces the
/// look and never ends the hold (#2077).
const PARENT_CHECK: Duration = Duration::from_millis(100);
/// How often a jar whose holder went unanswered looks for its exit status.
const HOLDER_POLL: Duration = Duration::from_millis(5);

/// `spyc-jar hold-handover`: keep an upgrade's sockets alive across `exec`.
///
/// It takes the blob pipe and the sockets on standard input, then the blob;
/// says so; writes the blob into the pipe for the new image; and keeps the
/// sockets until the new image ends this process, or the jar's process (its
/// parent, the same across the `exec`) has gone. It ends on one of those
/// events and never on a clock: until the new image has its descriptors,
/// the holder's copies are all that keep macOS from flushing the sockets,
/// and a new image that comes late (stopped, or starved on a loaded
/// machine) is told from one that never will by nothing the holder can see
/// (#2077). A new image that fails after it has them ends the holder as
/// well, and one that can't read the handover's head holds what crossed
/// until the jar goes, and this holder with it.
pub fn hold_stdin() -> anyhow::Result<()> {
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};
    let sock = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    let mut space = vec![
        std::mem::MaybeUninit::uninit();
        rustix::cmsg_space!(ScmRights(handover::MAX_CONNS + 2))
    ];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let mut byte = [0u8; 1];
    rustix::net::recvmsg(
        &sock,
        &mut [std::io::IoSliceMut::new(&mut byte)],
        &mut control,
        RecvFlags::empty(),
    )
    .context("receive the sockets")?;
    let mut held: Vec<OwnedFd> = control
        .drain()
        .filter_map(|m| match m {
            RecvAncillaryMessage::ScmRights(r) => Some(r.collect::<Vec<_>>()),
            _ => None,
        })
        .flatten()
        .collect();
    if held.is_empty() {
        bail!("no blob pipe");
    }
    let pipe = std::fs::File::from(held.remove(0));
    let blob = read_blob(&mut &sock)?;
    // The new image reads the blob as the holder writes it; a pipe holds far
    // less than a blob. The writer starts before the answer, so a holder the
    // OS gives no thread for it (review finding B1) goes unanswered, and
    // says why by its exit status: the upgrade is busy, not failed (A2).
    let started = crate::threads::start("jar-blob-out", move || {
        let mut pipe = pipe;
        let _ = pipe.write_all(&(blob.len() as u64).to_be_bytes());
        // A debug build may be held here, mid-blob, as a stopped holder is.
        crate::pause::at("holder-blob");
        let _ = pipe.write_all(&blob);
    });
    let Ok(writer) = started else {
        std::process::exit(HOLDER_BUSY);
    };
    (&sock).write_all(b"k").context("answer")?;
    holder_fault(writer);
    let parent = rustix::process::getppid();
    while rustix::process::getppid() == parent {
        std::thread::sleep(parent_check());
    }
    drop(held);
    Ok(())
}

/// A blob as a holder and a new image take it: its length (u64), then its
/// bytes.
pub fn read_blob(r: &mut impl Read) -> anyhow::Result<Vec<u8>> {
    let mut len = [0u8; 8];
    r.read_exact(&mut len).context("the blob's length")?;
    let len = u64::from_be_bytes(len);
    if len > MAX_BLOB {
        bail!("a blob of {len} bytes is over the limit");
    }
    let mut blob = vec![0u8; usize::try_from(len)?];
    r.read_exact(&mut blob).context("the blob")?;
    Ok(blob)
}

/// [`PARENT_CHECK`], or in a debug build `SPYC_JAR_PARENT_CHECK_MS`. A
/// release build reads no environment for it.
#[cfg(debug_assertions)]
fn parent_check() -> Duration {
    crate::knobs::var("SPYC_JAR_PARENT_CHECK_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(PARENT_CHECK, Duration::from_millis)
}

#[cfg(not(debug_assertions))]
const fn parent_check() -> Duration {
    PARENT_CHECK
}

/// A debug build's holder stops itself, once the new image has the whole
/// blob, when `SPYC_JAR_HOLDER_FAULT` is `stop`: a holder no `SIGTERM`
/// ends. A release build has no such hook.
#[cfg(debug_assertions)]
fn holder_fault(writer: std::thread::JoinHandle<()>) {
    if crate::knobs::var("SPYC_JAR_HOLDER_FAULT").as_deref() == Ok("stop") {
        let _ = writer.join();
        let _ =
            rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::STOP);
    }
}

#[cfg(not(debug_assertions))]
fn holder_fault(_: std::thread::JoinHandle<()>) {}

/// How a holder whose socket ended before it answered went.
pub enum HolderWent {
    /// It exited [`HOLDER_BUSY`]: the machine couldn't give it what it needs;
    /// or a signal ended it, as an out-of-memory killer's does (#2070).
    Busy,
    /// It exited otherwise, or its status can't be read.
    Failed,
    /// It hadn't gone by its deadline.
    NotYet,
}

/// How `holder`, whose socket ended before it answered, went: its status
/// read without reaping it, waited for until `until` at most.
pub fn holder_went(holder: &std::process::Child, until: Instant) -> HolderWent {
    use rustix::process::{WaitId, WaitIdOptions};
    let pid = rustix::process::Pid::from_child(holder);
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    loop {
        match rustix::process::waitid(WaitId::Pid(pid), options) {
            Ok(Some(s))
                if s.exit_status() == Some(HOLDER_BUSY) || s.terminating_signal().is_some() =>
            {
                return HolderWent::Busy;
            }
            Ok(None) | Err(rustix::io::Errno::INTR) => {}
            Ok(Some(_)) | Err(_) => return HolderWent::Failed,
        }
        if Instant::now() >= until {
            return HolderWent::NotYet;
        }
        std::thread::sleep(HOLDER_POLL);
    }
}

/// Write all of `bytes` to `sock` by `until`. Written without blocking,
/// each wait a poll bounded by what's left: a blocking write's timeout
/// times each sleep inside it, so a reader taking a little at a time would
/// start it over and over.
pub fn write_until(sock: &UnixStream, bytes: &[u8], until: Instant) -> std::io::Result<()> {
    sock.set_nonblocking(true)?;
    let mut left = bytes;
    let written = loop {
        if left.is_empty() {
            break Ok(());
        }
        match (&*sock).write(left) {
            Ok(0) => break Err(std::io::ErrorKind::WriteZero.into()),
            Ok(n) => left = &left[n..],
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let time = until.saturating_duration_since(Instant::now());
                if time.is_zero() || !crate::jar::ready(sock, rustix::event::PollFlags::OUT, time) {
                    break Err(std::io::ErrorKind::TimedOut.into());
                }
            }
            Err(e) => break Err(e),
        }
    };
    let _ = sock.set_nonblocking(false);
    written
}
