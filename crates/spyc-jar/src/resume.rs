//! The new image's side of an upgrade (R33, step 5 of [`crate::upgrade`]):
//! `spyc-jar resume-handover`, run by the old image's `exec`. It takes the
//! descriptors waiting on standard input and the blob from the holder's
//! pipe, ends the holder, and resumes the jar, or holds what crossed when it
//! can't (`held.rs`). Only the binary an upgrade names runs this code.

use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};

use crate::handover;
use crate::holder::read_blob;
use crate::upgrade::FDS_TAG;

/// The tag, then the holder's pid.
const HEAD: usize = 8 + 4;
/// How long a new image hears nothing of the blob before it sends the
/// holder a continue signal, and again each time the silence lasts as long:
/// a holder stopped mid-blob goes on. It paces the signal and never ends the
/// read, which lasts while the holder's end of the pipe is open (#1921).
const BLOB_NUDGE: Duration = Duration::from_secs(1);

/// `spyc-jar resume-handover`: take over from the jar that just `exec`ed this
/// binary, from the descriptors waiting on standard input.
///
/// Whatever fails after the `exec` holds what crossed (review finding A5):
/// receiving the descriptors and the head included, the descriptors that
/// did come are held, the PTY master among them.
pub fn resume() -> anyhow::Result<()> {
    crate::clean_slate::settle();
    let mut fds: Vec<OwnedFd> = Vec::new();
    let holder = receive(&mut fds);
    for fd in &fds {
        let _ = rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::CLOEXEC);
    }
    // The sockets are this process's own, no longer in flight; the blob is
    // still unread and the holder still runs.
    crate::pause::at("resume-received");
    let mut fds = fds.into_iter();
    let pipe = fds.next();
    let blob = holder
        .as_ref()
        .map_err(|e| anyhow!("{e:#}"))
        .and_then(|&holder| take_blob(pipe, holder));
    // Every socket is ours now, and the blob if it came: the holder goes at
    // once, whether this image resumes or holds.
    if let Ok(holder) = holder {
        end_holder(holder);
    }
    let crossed = crate::held::Crossed {
        listener: fds.next().map(std::os::unix::net::UnixListener::from),
        master: fds.next(),
        conns: fds.map(UnixStream::from).collect(),
    };
    // SPYC-TRAP(jar-resume-contained): a resume that fails or panics must
    // leave `crossed` whole, or the program is lost with the image.
    let taken = blob.and_then(|blob| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| take_over(&blob, &crossed)))
            .unwrap_or_else(|p| Err(anyhow!("it panicked: {}", panic_text(p.as_ref()))))
    });
    match taken.and_then(crate::jar::Ready::launch) {
        Ok(shared) => {
            drop(crossed);
            crate::jar::accept_loop(&shared)
        }
        Err(e) => crate::held::hold(crossed, &format!("{e:#}")),
    }
}

/// The blob, from the pipe the holder writes it into, read for as long as
/// the holder's end of it is open (#1921): a holder held mid-blob, stopped or
/// on a machine that thrashes, still hands the program over. One silent for
/// [`BLOB_NUDGE`] is sent a continue signal, so a stopped one goes on. One
/// that goes closes its end, which ends the read, and the jar holds the
/// program. The jar closed its own copy of that end before the `exec`, so
/// the holder's is the only one.
fn take_blob(pipe: Option<OwnedFd>, holder: u32) -> anyhow::Result<Vec<u8>> {
    fault(Fault::Blob)?;
    let pipe = std::fs::File::from(pipe.context("no blob pipe")?);
    read_blob(&mut Nudging {
        pipe: &pipe,
        holder,
    })
}

/// Reads from the blob's pipe that wait while it is open, sending the
/// holder a continue signal at each [`BLOB_NUDGE`] of silence.
struct Nudging<'a> {
    pipe: &'a std::fs::File,
    holder: u32,
}

impl Read for Nudging<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // A closed end polls ready, and its read returns 0: the end.
        while !crate::jar::ready(self.pipe, rustix::event::PollFlags::IN, BLOB_NUDGE) {
            continue_holder(self.holder);
        }
        let mut pipe = self.pipe;
        pipe.read(buf)
    }
}

/// Send the holder `SIGCONT`, which a running process ignores. It is this
/// image's child, unreaped until [`end_holder`], so its pid names no other
/// process.
fn continue_holder(pid: u32) {
    if let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::CONT);
    }
}

/// Take the descriptors waiting on standard input into `fds`, then read the
/// handover's head: the holder's pid. Every descriptor that came is in `fds`
/// whatever fails after it came. Standard input is read where it is, not
/// through a copy, which a process with no descriptor to spare can't make.
fn receive(fds: &mut Vec<OwnedFd>) -> anyhow::Result<u32> {
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};
    let stdin = std::io::stdin();
    let sock = stdin.as_fd();
    let mut head = [0u8; HEAD];
    let mut space = vec![
        std::mem::MaybeUninit::uninit();
        rustix::cmsg_space!(ScmRights(handover::MAX_CONNS + 3))
    ];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let got = rustix::net::recvmsg(
        sock,
        &mut [std::io::IoSliceMut::new(&mut head)],
        &mut control,
        RecvFlags::empty(),
    )
    .context("receive the descriptors")?;
    for m in control.drain() {
        if let RecvAncillaryMessage::ScmRights(r) = m {
            fds.extend(r);
        }
    }
    fault(Fault::Head)?;
    let mut have = got.bytes;
    while have < HEAD {
        match rustix::io::read(sock, &mut head[have..]) {
            Ok(0) => bail!("the handover's head: the socket closed"),
            Ok(n) => have += n,
            Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e).context("the handover's head"),
        }
    }
    holder_of(&head).context("no handover on standard input")
}

/// The holder's pid a handover's head names: [`FDS_TAG`], then the pid
/// (u32); `None` for anything else.
pub fn holder_of(head: &[u8]) -> Option<u32> {
    let (tag, pid) = head.split_at_checked(FDS_TAG.len())?;
    if tag != FDS_TAG {
        return None;
    }
    pid.try_into().ok().map(u32::from_be_bytes)
}

/// End the holder and reap it. It holds nothing the new image needs once the
/// image has its descriptors, and `SIGKILL` ends one that ignores
/// `SIGTERM` or has stopped, which the reaping would wait on for good
/// (review finding A6).
// SPYC-TRAP(jar-holder-killed): the holder is ended with `SIGKILL`; one a
// gentler signal doesn't end holds the new image, and the program, for good.
fn end_holder(pid: u32) {
    if let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        let _ = rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::empty());
    }
}

/// Decode the blob and set the jar up from it, on copies of what crossed:
/// whatever fails, `crossed` is left for [`crate::held::hold`].
fn take_over(blob: &[u8], crossed: &crate::held::Crossed) -> anyhow::Result<crate::jar::Ready> {
    fault(Fault::Decode)?;
    let h = handover::decode(blob)?;
    let listener = crossed
        .listener
        .as_ref()
        .context("no listener")?
        .try_clone()
        .context("the listener")?;
    let master = crossed
        .master
        .as_ref()
        .context("no PTY master")?
        .try_clone()
        .context("the PTY master")?;
    if !rustix::termios::isatty(&master) {
        bail!("the PTY master isn't a terminal");
    }
    if crossed.conns.len() != h.conns.len() {
        bail!(
            "{} connections in the blob, {} descriptors",
            h.conns.len(),
            crossed.conns.len()
        );
    }
    let streams = crossed
        .conns
        .iter()
        .map(UnixStream::try_clone)
        .collect::<std::io::Result<Vec<_>>>()
        .context("the connections")?;
    let conns = h.conns.into_iter().zip(streams).collect();
    fault(Fault::Start)?;
    crate::jar::prepare(h.cfg, h.state, (h.child_pid, None), master, listener, conns)
}

/// What a panic said, as far as it can be told.
pub fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".into())
}

/// Where a debug build's resume may be made to fail.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    Head,
    Blob,
    Decode,
    Start,
}

/// A debug build's resume fails as `SPYC_JAR_RESUME_FAULT` asks: `head`
/// fails reading the handover's head once the descriptors have come, `blob`
/// leaves the blob unread, `error` fails decoding it, `panic` panics as the
/// jar starts. The tests that
/// a new image contains a resume it can't finish use it; a release build has
/// none.
#[cfg(debug_assertions)]
fn fault(at: Fault) -> anyhow::Result<()> {
    match (crate::knobs::var("SPYC_JAR_RESUME_FAULT").as_deref(), at) {
        (Ok("head"), Fault::Head) => bail!("the handover's head unread, as asked"),
        (Ok("blob"), Fault::Blob) => bail!("the blob left unread, as asked"),
        (Ok("error"), Fault::Decode) => bail!("a decoding fault, as asked"),
        (Ok("panic"), Fault::Start) => panic!("a start-up fault, as asked"),
        _ => Ok(()),
    }
}

#[cfg(not(debug_assertions))]
#[allow(clippy::unnecessary_wraps)]
const fn fault(_: Fault) -> anyhow::Result<()> {
    Ok(())
}
