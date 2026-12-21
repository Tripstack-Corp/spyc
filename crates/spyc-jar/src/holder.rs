//! `spyc-jar hold-handover`, the holder: a child of the jar that keeps an
//! upgrade's sockets alive across its `exec` (step 3 of [`crate::upgrade`]),
//! the blob's framing it and a new image share, and how the jar writes to
//! one and reads how one went.

use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};

use crate::handover;
use crate::proto::reason;
use crate::upgrade::{HOLDER_ANSWER, HOLDER_BUSY};
use crate::validation::a_crash;

/// The largest blob a holder or a new image takes.
const MAX_BLOB: u64 = 1 << 30;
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
/// well, and one that neither takes them nor ends it (it hangs, or can't
/// read the handover's head) keeps the holder for as long as that process
/// lives. The holder learns that the process has gone from the kernel as
/// it happens ([`JarEnd`]), never by asking for its parent now and then.
///
/// The watch is set before anything is taken: a holder that can't have one
/// goes before it answers, busy when the machine is short of descriptors or
/// memory, failed otherwise, and the upgrade is refused with the jar as it
/// was. Answering without it would leave a holder that either never lets go
/// of a gone jar's sockets or has to look for its end on a clock.
pub fn hold_stdin() -> anyhow::Result<()> {
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};
    let jar_end = match JarEnd::watch() {
        Ok(Some(end)) => end,
        // The jar has gone already: there is nothing to hold for.
        Ok(None) => return Ok(()),
        Err(e) if short_of_room(&e) => busy(),
        Err(e) => return Err(e).context("watch for the end of the jar's process"),
    };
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
    let Ok(writer) = started else { busy() };
    (&sock).write_all(b"k").context("answer")?;
    holder_fault(writer);
    jar_end.wait();
    drop(held);
    Ok(())
}

/// Go before answering, saying by the exit status that the machine couldn't
/// give the holder what it needs now (a thread, or a watch on the jar's
/// process): the upgrade is busy, not failed.
fn busy() -> ! {
    std::process::exit(HOLDER_BUSY)
}

/// Whether `e` is the machine's for now (no descriptor, no memory), which
/// only defers the upgrade, rather than the binary's.
fn short_of_room(e: &std::io::Error) -> bool {
    use rustix::io::Errno;
    matches!(
        Errno::from_io_error(e),
        Some(Errno::MFILE | Errno::NFILE | Errno::NOMEM | Errno::AGAIN)
    )
}

/// The end of the jar's process, as the kernel reports it: on macOS a
/// kqueue's `EVFILT_PROC` with `NOTE_EXIT` on it, on Linux a pidfd of it,
/// which polls readable once it has exited. Each names the process, not the
/// image it runs, so the jar's own `exec` leaves it be, and each is the
/// holder's alone, made after its start: nothing the jar starts, nor its
/// program, holds a part of it, as each would the write end of a pipe the
/// jar kept across its `exec` for the holder to read the end of. A pipe
/// would also need the old jar to make it, and a version-1 jar makes none,
/// where these need nothing of the jar that starts the holder.
struct JarEnd(Watched);

#[cfg(target_os = "macos")]
type Watched = nix::sys::event::Kqueue;
#[cfg(target_os = "linux")]
type Watched = OwnedFd;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
type Watched = ();

impl JarEnd {
    /// Watch for this process's parent, the jar, to end; `None` when it has
    /// gone already. The parent is asked for again once the watch is set:
    /// a jar that went first left the holder another parent, and its pid
    /// may name a stranger by then.
    fn watch() -> std::io::Result<Option<Self>> {
        let Some(jar) = rustix::process::getppid() else {
            return Ok(None);
        };
        let watched = match watch_on(jar) {
            Err(e) if rustix::io::Errno::from_io_error(&e) == Some(rustix::io::Errno::SRCH) => {
                return Ok(None);
            }
            watched => watched?,
        };
        Ok((rustix::process::getppid() == Some(jar)).then_some(Self(watched)))
    }

    /// Return once the jar's process has ended.
    #[cfg(target_os = "macos")]
    fn wait(&self) {
        use nix::sys::event::{EvFlags, EventFilter, FilterFlag, KEvent};
        let mut seen = [KEvent::new(
            0,
            EventFilter::EVFILT_PROC,
            EvFlags::empty(),
            FilterFlag::empty(),
            0,
            0,
        )];
        loop {
            match self.0.kevent(&[], &mut seen, None) {
                Ok(0) | Err(nix::errno::Errno::EINTR) => {}
                Ok(_) => return,
                Err(_) => hold_for_good(),
            }
        }
    }

    /// Return once the jar's process has ended.
    #[cfg(target_os = "linux")]
    fn wait(&self) {
        use rustix::event::{PollFd, PollFlags};
        let mut fds = [PollFd::new(&self.0, PollFlags::IN)];
        loop {
            match rustix::event::poll(&mut fds, None) {
                Ok(0) | Err(rustix::io::Errno::INTR) => {}
                Ok(_) => return,
                Err(_) => hold_for_good(),
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    const fn wait(&self) {}
}

/// Hold on until the new image's `SIGKILL`: a wait the kernel failed, for
/// no cause it gives, says nothing of the jar's process, and letting go of
/// the sockets while it lives would lose them (#2077).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn hold_for_good() -> ! {
    loop {
        std::thread::park();
    }
}

/// A kqueue that reports `jar`'s exit.
#[cfg(target_os = "macos")]
fn watch_on(jar: rustix::process::Pid) -> std::io::Result<Watched> {
    use nix::sys::event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue};
    let ident = usize::try_from(jar.as_raw_pid()).map_err(std::io::Error::other)?;
    let queue = Kqueue::new()?;
    let exit = KEvent::new(
        ident,
        EventFilter::EVFILT_PROC,
        EvFlags::EV_ADD | EvFlags::EV_ONESHOT,
        FilterFlag::NOTE_EXIT,
        0,
        0,
    );
    queue.kevent(&[exit], &mut [], None)?;
    Ok(queue)
}

/// A pidfd of `jar`, readable once it has exited (Linux 5.3 and later).
#[cfg(target_os = "linux")]
fn watch_on(jar: rustix::process::Pid) -> std::io::Result<Watched> {
    Ok(rustix::process::pidfd_open(
        jar,
        rustix::process::PidfdFlags::empty(),
    )?)
}

/// No watch elsewhere: the holder goes before it answers.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn watch_on(_: rustix::process::Pid) -> std::io::Result<Watched> {
    Err(std::io::ErrorKind::Unsupported.into())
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
    if crate::knobs::var("SPYC_JAR_HOLDER_FAULT").as_deref() == Ok("stop") {
        let _ = writer.join();
        let _ =
            rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::STOP);
    }
}

#[cfg(not(debug_assertions))]
fn holder_fault(_: std::thread::JoinHandle<()>) {}

/// How a holder whose socket ended before it answered went.
#[derive(Clone, Copy)]
pub enum HolderWent {
    /// It exited [`HOLDER_BUSY`]: the machine couldn't give it what it needs.
    Busy,
    /// A signal other than a crash's ended it, as an out-of-memory killer's
    /// does: the machine's doing (#2070, owner ruling 76.6).
    Ended(i32),
    /// It crashed: a signal [`a_crash`] names ended it (owner ruling 76.6).
    Crashed(i32),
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
            Ok(Some(s)) => return how_it_went(&s),
            Ok(None) | Err(rustix::io::Errno::INTR) => {}
            Err(_) => return HolderWent::Failed,
        }
        if Instant::now() >= until {
            return HolderWent::NotYet;
        }
        std::thread::sleep(HOLDER_POLL);
    }
}

/// How a holder that has gone went, by its exit status.
fn how_it_went(s: &rustix::process::WaitIdStatus) -> HolderWent {
    match (s.exit_status(), s.terminating_signal()) {
        (Some(HOLDER_BUSY), _) => HolderWent::Busy,
        (_, Some(signal)) if a_crash(signal) => HolderWent::Crashed(signal),
        (_, Some(signal)) => HolderWent::Ended(signal),
        _ => HolderWent::Failed,
    }
}

/// What the jar answers for a holder of `binary` that went as `went` before
/// it answered, its socket ended by `e`: busy (reason 5) when the machine
/// couldn't give it what it needs, or a signal other than a crash's ended it,
/// or it ran past its deadline; failed (reason 7) when it crashed or exited
/// otherwise.
pub fn unanswered(
    binary: &Path,
    went: HolderWent,
    e: &dyn std::fmt::Display,
) -> (u16, anyhow::Error) {
    let binary = binary.display();
    match went {
        HolderWent::Busy => (
            reason::UPGRADE_BUSY,
            anyhow!("{binary} couldn't hold the handover now"),
        ),
        HolderWent::Ended(signal) => (
            reason::UPGRADE_BUSY,
            anyhow!(
                "{binary} was ended by signal {signal} before it held the handover, no crash of its own; the upgrade can be tried again"
            ),
        ),
        HolderWent::Crashed(signal) => (
            reason::UPGRADE_FAILED,
            anyhow!("{binary} crashed (signal {signal}) before it held the handover"),
        ),
        // Not gone by its deadline: it ran out of it, as one that never
        // answers does, whatever it would have exited with.
        HolderWent::NotYet => (
            reason::UPGRADE_BUSY,
            anyhow!("{binary} didn't say it held the handover within {HOLDER_ANSWER:?}"),
        ),
        HolderWent::Failed => (
            reason::UPGRADE_FAILED,
            anyhow!("{binary} didn't hold the handover: no word from the holder: {e}"),
        ),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What the jar answers for a holder that ends itself by `signal` (its
    /// name, as `kill` takes it) before it answers, its socket ended. Its
    /// status is read once it has gone, before it is reaped, as the jar
    /// reads it; it dumps no core.
    fn answer_when_ended_by(signal: &str) -> u16 {
        use rustix::process::{WaitId, WaitIdOptions};
        let mut holder = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("ulimit -c 0; kill -{signal} $$")])
            .spawn()
            .unwrap();
        let pid = rustix::process::Pid::from_child(&holder);
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
        let status = rustix::process::waitid(WaitId::Pid(pid), options)
            .unwrap()
            .unwrap();
        holder.wait().unwrap();
        let went = how_it_went(&status);
        let (why, e) = unanswered(Path::new("/x/spyc-jar"), went, &"the socket ended");
        eprintln!("SIG{signal}: reason {why}: {e:#}");
        why
    }

    /// Owner ruling 76.6: a holder that crashes (`SIGSEGV`, `SIGBUS`,
    /// `SIGILL`, `SIGABRT`, `SIGFPE`, `SIGSYS`, `SIGTRAP`) before it answers
    /// failed by its own doing, and fails the upgrade (7).
    #[test]
    fn a_holder_that_crashes_fails_the_upgrade() {
        let wrong: Vec<String> = ["SEGV", "BUS", "ILL", "ABRT", "FPE", "SYS", "TRAP"]
            .into_iter()
            .map(|s| (s, answer_when_ended_by(s)))
            .filter(|&(_, why)| why != reason::UPGRADE_FAILED)
            .map(|(s, why)| format!("SIG{s} answered {why}"))
            .collect();
        assert!(wrong.is_empty(), "a crash fails the upgrade (7): {wrong:?}");
    }

    /// Owner ruling 76.6: any other signal that ends a holder before it
    /// answers, named (`SIGTERM`, `SIGKILL`, an out-of-memory killer's) or
    /// not (`SIGUSR1`), is the machine's doing, and the upgrade is busy (5).
    #[test]
    fn a_holder_any_other_signal_ends_is_busy() {
        for s in ["TERM", "KILL", "USR1"] {
            assert_eq!(
                answer_when_ended_by(s),
                reason::UPGRADE_BUSY,
                "SIG{s} is busy (5)"
            );
        }
    }
}
