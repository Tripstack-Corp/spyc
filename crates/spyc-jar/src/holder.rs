//! `spyc-jar hold-handover`, the holder: a child of the jar that keeps an
//! upgrade's sockets alive across its `exec` (step 3 of [`crate::upgrade`]),
//! and the blob's framing it and a new image share.

use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};

use crate::handover;
use crate::upgrade::HOLDER_BUSY;

/// The largest blob a holder or a new image takes.
const MAX_BLOB: u64 = 1 << 30;
/// The most a holder waits for the new image to end it. A holder ends on an
/// event: the new image's `SIGKILL` once it has its descriptors, or the
/// jar's process going. Letting go any sooner loses every connection still
/// in flight, so the clock is only a backstop for a new image that hangs.
const HOLD_BACKSTOP: Duration = Duration::from_secs(600);
/// How often a holder looks for the jar's process to have gone.
const PARENT_CHECK: Duration = Duration::from_millis(100);

/// `spyc-jar hold-handover`: keep an upgrade's sockets alive across `exec`.
///
/// It takes the blob pipe and the sockets on standard input, then the blob;
/// says so; writes the blob into the pipe for the new image; and keeps the
/// sockets until the new image ends this process, or the jar's process (its
/// parent, the same across the `exec`) has gone, or [`HOLD_BACKSTOP`].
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
    let until = Instant::now() + HOLD_BACKSTOP;
    while rustix::process::getppid() == parent && Instant::now() < until {
        std::thread::sleep(PARENT_CHECK);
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

/// A debug build's holder stops itself, once the new image has the whole
/// blob, when `SPYC_JAR_HOLDER_FAULT` is `stop`: a holder no `SIGTERM`
/// ends. A release build has no such hook.
#[cfg(debug_assertions)]
fn holder_fault(writer: std::thread::JoinHandle<()>) {
    if std::env::var("SPYC_JAR_HOLDER_FAULT").as_deref() == Ok("stop") {
        let _ = writer.join();
        let _ =
            rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::STOP);
    }
}

#[cfg(not(debug_assertions))]
fn holder_fault(_: std::thread::JoinHandle<()>) {}
