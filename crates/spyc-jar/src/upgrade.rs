//! Stage 3 (R33): the jar replaces its own binary while its program runs on.
//!
//! 1. Every thread that may hold bytes in flight parks at a safe point: the
//!    PTY reader between reads, each connection's reader between frames and
//!    its writer between batches, the acceptor and the child waiter.
//! 2. The jar's state is encoded as a [`handover`](crate::handover) blob, and
//!    the new binary must accept it (`validate-handover`) within a deadline.
//! 3. `BINARY hold-handover` takes copies of the listener and every
//!    connection, and the blob with the write end of a pipe, and holds the
//!    sockets until the new image has its own. macOS flushes a unix socket
//!    whose every reference is in flight, as these are from the `exec` until
//!    the new image receives them, whenever its collector runs (any unix
//!    socket closing anywhere sets it off), and both ends then read
//!    end-of-file. The collector looks only at sockets that were once in
//!    flight themselves, so the socketpair that carries them doesn't count as
//!    holding them; the holder's copies do. The holder writes the blob into
//!    the pipe, so the blob is only ever in memory (R19).
//! 4. The pipe's read end, the listener, the PTY master and every connection
//!    travel as `SCM_RIGHTS` over a socketpair whose other end becomes the new
//!    image's standard input, so the new image receives them as owned
//!    descriptors with nothing `unsafe`.
//! 5. The jar `exec`s `BINARY resume-handover`: same PID, same session, same
//!    child. It takes its descriptors, reads the blob from the pipe, then ends
//!    the holder and reaps it.
//!
//! Any failure before the `exec` unparks everything and refuses the upgrade:
//! the old jar runs on as if nothing happened. A new image that can't decode
//! the blob or start from it holds what crossed instead (`held.rs`).
//!
//! Every step runs one file (decision L, [`crate::store`]): the named binary
//! when it's an entry of the jar's store, or the jar's own copy of it, made
//! before anything parks. The named path is never looked up again, so a
//! file replaced there meanwhile never runs. The validator must print its
//! proof line, since its exit status alone proves nothing, and it has one
//! deadline for its exit and its output, after which its whole process
//! group is ended.
//!
//! Lookups and connections yet to say `hello` are neither waited for nor
//! carried: they hold nothing, and are closed at the `exec` (review finding
//! 5). Input the program hasn't taken can't be carried either, so an upgrade
//! waits until there is none.

use std::collections::HashMap;
use std::io::{IoSlice, Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage};

use crate::handover;
use crate::jar::{Conn, Shared, Who};
use crate::proto::{Msg, Role, reason};
use crate::state::ConnState;

/// How often an upgrade looks for every thread to have reached its park.
const PARK_POLL: Duration = Duration::from_millis(20);

/// The message that travels with the descriptors.
pub const FDS_TAG: &[u8; 8] = b"SPYCJARF";
/// The tag, then the holder's pid.
const HEAD: usize = 8 + 4;
/// The largest blob a holder or a new image takes.
const MAX_BLOB: u64 = 1 << 30;
/// The most a holder waits for the new image to end it. A holder ends on an
/// event: the new image's `SIGKILL` once it has its descriptors, or the
/// jar's process going. Letting go any sooner loses every connection still
/// in flight, so the clock is only a backstop for a new image that hangs.
const HOLD_BACKSTOP: Duration = Duration::from_secs(600);
/// How often a holder looks for the jar's process to have gone.
const PARENT_CHECK: Duration = Duration::from_millis(100);
/// How long a holder has to say it holds the sockets, with the jar parked.
pub(crate) const HOLDER_ANSWER: Duration = Duration::from_secs(5);
/// How long a new image waits for the blob's next bytes once it has its
/// descriptors: a deadline on silence, not on the whole blob, which may be
/// megabytes through a pipe. A holder that sends nothing for this long holds
/// the new image no longer, which then holds the program (review finding A6).
pub(crate) const BLOB_WAIT: Duration = Duration::from_secs(2);
/// How often a jar whose holder went unanswered looks for its exit status.
const HOLDER_POLL: Duration = Duration::from_millis(5);
/// A holder's exit status when the machine can't give it what it needs now.
///
/// It goes before it answers (no thread, review finding A2), and the upgrade
/// is busy (reason 5) rather than failed; any other exit before the answer
/// is the binary's failure (reason 7). No other exit of the binary gives
/// it, `cli::WIRE_NOT_SERVED` (an unknown subcommand) above all: a jar reads
/// this status for its whole life, so it is `EX_OSERR`, the binary's alone.
pub const HOLDER_BUSY: i32 = 71;
/// How long the connections have to take their last frames before the
/// handover, all of them together.
pub(crate) const FLUSH_DEADLINE: Duration = Duration::from_secs(1);
pub(crate) const PARK_DEADLINE: Duration = Duration::from_secs(3);
/// The first validation runs while the program is served, so running out
/// costs nothing but the wait: a long backstop, for a cold binary on a
/// loaded machine.
pub(crate) const FIRST_VALIDATION: Duration = Duration::from_secs(30);
/// The second runs parked, on a binary whose first run is paid: short.
pub(crate) const PARKED_VALIDATION: Duration = Duration::from_secs(5);
// A first run slower than a parked validation may be is still paid while the
// program is served; the test of that stretches the first run's backstop.
const _: () = assert!(FIRST_VALIDATION.as_millis() > PARKED_VALIDATION.as_millis());
/// How long a validator's output may trail its exit.
pub(crate) const OUTPUT_GRACE: Duration = Duration::from_secs(1);

/// The proof line's first field: a validator prints it, the blob's instance
/// and the bytes it decoded.
pub const PROOF: &str = "spyc-jar-handover-ok";

/// Start an upgrade to `binary`, asked for on `reply`, which hears why if it
/// fails. On success nothing is sent from here: the new image announces
/// itself with `Upgraded` on every connection it carried.
pub(crate) fn begin(shared: &Arc<Shared>, reply: &Arc<Conn>, binary: String) {
    if shared.upgrade_claimed.swap(true, Ordering::SeqCst) {
        reply.send(
            shared,
            &Msg::Refused {
                reason: reason::UPGRADE_BUSY,
                why: "an upgrade is already under way".into(),
            },
        );
        return;
    }
    let started = {
        let shared = Arc::clone(shared);
        let reply = Arc::clone(reply);
        crate::threads::start("jar-upgrade", move || run_upgrade(&shared, &reply, &binary))
    };
    // No thread for the upgrade (review finding B1): it is busy, and the
    // claim goes, so the next one may run.
    if let Err(e) = started {
        shared.upgrade_claimed.store(false, Ordering::SeqCst);
        reply.send(
            shared,
            &Msg::Refused {
                reason: reason::UPGRADE_BUSY,
                why: format!("upgrade refused: no thread for it: {e}"),
            },
        );
    }
}

/// An upgrade's own thread: run it, and on failure unpark everything, let
/// the claim go and tell `reply` why.
fn run_upgrade(shared: &Shared, reply: &Conn, binary: &str) {
    {
        // The blob always has a program (decision M): nothing is copied or
        // run for an upgrade asked before it has started.
        let (why, err) = if shared.child_pid() == 0 {
            (
                reason::UPGRADE_BUSY,
                anyhow!("the program hasn't started: the jar waits for its first owner"),
            )
        } else {
            match one_file(shared, binary) {
                Ok(image) => {
                    let failed = run(shared, &image.path);
                    // Review finding A3: a copy made for an upgrade that
                    // didn't happen goes; a store entry stays.
                    if image.copied {
                        crate::store::remove_copy(&image.path);
                    }
                    failed
                }
                Err(e) => e,
            }
        };
        shared.park_bell.hush();
        shared.upgrading.store(false, Ordering::SeqCst);
        shared.upgrade_claimed.store(false, Ordering::SeqCst);
        shared.wake_parked();
        shared.wake();
        reply.send(
            shared,
            &Msg::Refused {
                reason: why,
                why: format!("upgrade refused: {err:#}"),
            },
        );
    }
}

/// The file this jar runs from: an entry of its store, its own copy, or for
/// a jar started from anywhere else, that path.
pub(crate) fn own_image() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

/// Where a jar with no store keeps its copies: beside its socket.
pub(crate) fn copies_dir(shared: &Shared) -> PathBuf {
    shared
        .cfg
        .socket
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .join(crate::store::COPIES)
}

/// The one file an upgrade to `binary` runs (decision L, part 1).
fn one_file(shared: &Shared, binary: &str) -> Result<crate::store::OneFile, (u16, anyhow::Error)> {
    let named = Path::new(binary);
    if !named.is_absolute() {
        return Err((reason::INVALID, anyhow!("{binary} isn't an absolute path")));
    }
    let store = crate::store::store_of(&own_image());
    // SPYC-TRAP(jar-upgrade-one-file): every step after this runs the file it
    // returns; looking `named` up again would run whatever is there by then.
    crate::store::one_file(named, store.as_deref(), &copies_dir(shared)).map_err(|e| {
        let machines = e
            .chain()
            .find_map(|c| c.downcast_ref::<std::io::Error>())
            .is_some_and(|io| !crate::validation::the_binarys_fault(io));
        let why = if machines {
            reason::UPGRADE_BUSY
        } else {
            reason::UPGRADE_REJECTED
        };
        (why, e)
    })
}

/// Park, validate, hand over and `exec`. Returns only on failure, with its
/// `proto::reason`.
fn run(shared: &Shared, binary: &Path) -> (u16, anyhow::Error) {
    match try_run(shared, binary) {
        Ok(never) => match never {},
        Err(e) => e,
    }
}

#[expect(
    clippy::significant_drop_tightening,
    reason = "the listener is handed over under its lock"
)]
fn try_run(
    shared: &Shared,
    binary: &Path,
) -> Result<std::convert::Infallible, (u16, anyhow::Error)> {
    let busy = |e: anyhow::Error| (reason::UPGRADE_BUSY, e);
    let failed = |e: anyhow::Error| (reason::UPGRADE_FAILED, e);
    // A new binary's first run is slow (about 263 ms on macOS for a new
    // file), and one that isn't a jar is refused here: both while the program
    // is still served. The parked validation below is the one that counts.
    crate::validation::validate(
        binary,
        &blob_now(shared),
        shared.cfg.instance,
        crate::limits::stretched(crate::limits::Stretch::Validation, FIRST_VALIDATION),
    )?;
    // The first run is done, and nothing has parked yet.
    crate::pause::at("upgrade-validated");
    shared.upgrading.store(true, Ordering::SeqCst);
    shared.park_bell.ring();
    shared.wake();
    shared.wake_inbox();
    // Parking begun: the bell rung, nothing yet waited for.
    crate::pause::at("upgrade-rang");
    wait_parked(shared).map_err(busy)?;
    crate::pause::at("upgrade-parked");
    if shared.input_left_after_writing() {
        return Err(busy(anyhow!(
            "the program hasn't read the input it was sent"
        )));
    }
    let st = shared.lock();
    let conns = shared.conns();
    let ids = flush_all(&conns, st.owner).map_err(busy)?;
    let outs: Vec<&UnixStream> = ids.iter().map(|id| &*conns[id].sock).collect();
    let states = conn_states(&conns, &ids);
    if states.len() > handover::MAX_CONNS {
        return Err(busy(anyhow!(
            "{} connections, more than a handover carries",
            states.len()
        )));
    }
    let blob = handover::encode_parts(&shared.cfg, shared.child_pid(), &st, &states);
    crate::validation::validate(binary, &blob, shared.cfg.instance, PARKED_VALIDATION)?;

    // No descriptor for these is the machine's for now (review finding A2).
    let (blob_read, blob_write) = pipe().map_err(busy)?;
    let (to_image, image_stdin) = crate::jar::pair().context("socketpair").map_err(busy)?;
    // Held across the handover: the holder and the new image take this
    // listener, and no connection may be accepted in between.
    let listener = shared
        .listener
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let held: Vec<BorrowedFd<'_>> = [blob_write.as_fd(), listener.as_fd()]
        .into_iter()
        .chain(outs.iter().map(|s| s.as_fd()))
        .collect();
    // SPYC-TRAP(jar-upgrade-holder): without these copies, macOS flushes
    // every connection while it is in flight across the `exec`.
    let mut holder = hold(binary, &held, &blob)?;
    drop(blob_write);
    let mut fds: Vec<BorrowedFd<'_>> =
        vec![blob_read.as_fd(), listener.as_fd(), shared.master.as_fd()];
    fds.extend(outs.iter().map(|s| s.as_fd()));
    let mut space =
        vec![std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(fds.len()))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        end_group(&mut holder);
        return Err(failed(anyhow!("the descriptors don't fit one message")));
    }
    let pid = holder.id().to_be_bytes();
    let iov = [IoSlice::new(FDS_TAG), IoSlice::new(&pid)];
    if let Err(e) = rustix::net::sendmsg(&to_image, &iov, &mut control, crate::jar::NO_SIGNAL) {
        end_group(&mut holder);
        return Err(failed(anyhow!("send the descriptors: {e}")));
    }
    drop(to_image);
    // What stays behind is closed rather than left open in the new image.
    for (_, c) in conns.iter().filter(|(id, _)| !ids.contains(id)) {
        c.close();
    }
    for (_, sock) in shared
        .tokenless
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        let _ = sock.shutdown(std::net::Shutdown::Both);
    }
    // SPYC-TRAP(jar-lock-crosses-exec): the lock is the process's while its
    // descriptor stays open, so the descriptor crosses and the new image
    // holds the lock without ever opening its file.
    crate::lock::cross_exec(true);
    // `PREVIOUS`: the image this one runs from, for a new image that can't
    // resume to switch back to.
    // The jar's name, as its starter gave it, crosses too: `ps` shows it.
    let name = std::env::args_os()
        .next()
        .unwrap_or_else(|| "spyc-jar".into());
    let err = Command::new(binary)
        .arg0(name)
        .arg("resume-handover")
        .arg(own_image())
        .stdin(Stdio::from(OwnedFd::from(image_stdin)))
        .exec();
    // The `exec` failed, and std has already put the socketpair on standard
    // input, where it would keep a copy of every descriptor.
    if let Ok(null) = std::fs::File::open("/dev/null") {
        let _ = rustix::stdio::dup2_stdin(&null);
    }
    crate::lock::cross_exec(false);
    end_group(&mut holder);
    drop(outs);
    drop(conns);
    drop(st);
    Err(failed(anyhow!("exec {}: {err}", binary.display())))
}

/// The connections a handover carries: all but lookups, in order.
fn carried(conns: &HashMap<u64, Arc<Conn>>) -> Vec<u64> {
    let mut ids: Vec<u64> = conns
        .iter()
        .filter(|(_, c)| c.role != Role::Lookup)
        .map(|(id, _)| *id)
        .collect();
    ids.sort_unstable();
    ids
}

fn conn_states(conns: &HashMap<u64, Arc<Conn>>, ids: &[u64]) -> Vec<ConnState> {
    ids.iter()
        .map(|id| {
            let c = &conns[id];
            ConnState {
                id: *id,
                role: c.role,
                cursor: *c.cursor.lock().unwrap_or_else(PoisonError::into_inner),
                exit_sent: c.exit_sent.load(Ordering::SeqCst),
                fg_sent: c.fg_sent.load(Ordering::SeqCst),
            }
        })
        .collect()
}

/// The jar as a blob now, nothing parked: what the first validation checks.
fn blob_now(shared: &Shared) -> Vec<u8> {
    let st = shared.lock();
    let states = {
        let conns = shared.conns();
        conn_states(&conns, &carried(&conns))
    };
    handover::encode_parts(&shared.cfg, shared.child_pid(), &st, &states)
}

/// Every writer is parked: what waits in an outbox goes out now, ahead of
/// `Upgraded`. One deadline for all of it: a reader taking a byte at a time
/// can't hold the jar parked. The owner goes first, and one that can't take
/// its frames in time (a spyc starved by load) keeps them and its
/// connection, and the upgrade waits: its lease is in the blob, so it can't
/// stay behind. A reader that can't stays behind, closed. Returns the
/// connections to carry, in order.
fn flush_all(conns: &HashMap<u64, Arc<Conn>>, owner: Option<u64>) -> anyhow::Result<Vec<u64>> {
    let until = Instant::now() + FLUSH_DEADLINE;
    let mut ids = carried(conns);
    ids.sort_by_key(|id| Some(*id) != owner);
    let mut kept = Vec::with_capacity(ids.len());
    for id in ids {
        let conn = &conns[&id];
        match flush(conn, until) {
            Ok(()) => kept.push(id),
            Err(left) if Some(id) == owner => {
                conn.put_back(left);
                bail!("the owner didn't take its last frames within {FLUSH_DEADLINE:?}");
            }
            Err(_) => conn.close(),
        }
    }
    kept.sort_unstable();
    Ok(kept)
}

/// Write what waits in `conn`'s outbox, its writer being parked, by `until`.
/// What the client won't take in time is handed back, from the first byte
/// not written.
fn flush(conn: &Conn, until: Instant) -> Result<(), Vec<u8>> {
    let bytes = conn.take_outbox();
    if bytes.is_empty() {
        return Ok(());
    }
    // Written without blocking, each wait bounded by what's left of the
    // deadline: a blocking write's timeout times each sleep inside it, and a
    // reader that takes a byte at a time starts every sleep over.
    if conn.sock.set_nonblocking(true).is_err() {
        return Err(bytes);
    }
    let mut left = bytes.as_slice();
    while !left.is_empty() {
        match (&*conn.sock).write(left) {
            Ok(0) => break,
            Ok(n) => left = &left[n..],
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let time = until.saturating_duration_since(Instant::now());
                if time.is_zero()
                    || !crate::jar::ready(&*conn.sock, rustix::event::PollFlags::OUT, time)
                {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = conn.sock.set_nonblocking(false);
    if left.is_empty() {
        Ok(())
    } else {
        Err(left.to_vec())
    }
}

/// A pipe whose ends don't cross an `exec` unless handed over.
fn pipe() -> anyhow::Result<(OwnedFd, OwnedFd)> {
    let (r, w) = rustix::pipe::pipe().context("pipe")?;
    rustix::io::fcntl_setfd(&r, rustix::io::FdFlags::CLOEXEC)?;
    rustix::io::fcntl_setfd(&w, rustix::io::FdFlags::CLOEXEC)?;
    Ok((r, w))
}

/// Start `binary` holding `held` (step 3): the blob pipe's write end first,
/// then the sockets. It reads the blob after them, and answers once it has
/// both. It runs in a process group of its own: anything it starts holds
/// the sockets in flight too, so a holder that fails is ended with all of
/// it. Taking the blob and answering share one deadline, since the jar is
/// parked meanwhile, and a holder that runs out of it (one that doesn't
/// read, or doesn't answer) makes the upgrade busy (reason 5): a loaded
/// machine only defers it.
fn hold(
    binary: &Path,
    held: &[BorrowedFd<'_>],
    blob: &[u8],
) -> Result<std::process::Child, (u16, anyhow::Error)> {
    let failed = |e: anyhow::Error| {
        (
            reason::UPGRADE_FAILED,
            e.context(format!("{} didn't hold the handover", binary.display())),
        )
    };
    let (ours, theirs) = crate::jar::pair()
        .context("socketpair")
        .map_err(|e| (reason::UPGRADE_BUSY, e))?;
    let mut child = Command::new(binary)
        .arg("hold-handover")
        .process_group(0)
        .stdin(Stdio::from(OwnedFd::from(theirs)))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            // The OS that won't start the holder now (no process, descriptor
            // or memory) only defers the upgrade (review finding A2).
            let why = if crate::validation::the_binarys_fault(&e) {
                reason::UPGRADE_FAILED
            } else {
                reason::UPGRADE_BUSY
            };
            let e =
                anyhow::Error::new(e).context(format!("run {} hold-handover", binary.display()));
            (
                why,
                e.context(format!("{} didn't hold the handover", binary.display())),
            )
        })?;
    let given = (|| -> anyhow::Result<()> {
        let mut space =
            vec![std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(held.len()))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if !control.push(SendAncillaryMessage::ScmRights(held)) {
            bail!("the sockets don't fit one message");
        }
        rustix::net::sendmsg(
            &ours,
            &[IoSlice::new(b"h")],
            &mut control,
            crate::jar::NO_SIGNAL,
        )?;
        Ok(())
    })();
    if let Err(e) = given {
        end_group(&mut child);
        return Err(failed(e));
    }
    let until = Instant::now() + HOLDER_ANSWER;
    let answered = write_until(&ours, &(blob.len() as u64).to_be_bytes(), until)
        .and_then(|()| write_until(&ours, blob, until))
        .and_then(|()| {
            let left = until.saturating_duration_since(Instant::now());
            ours.set_read_timeout(Some(left.max(crate::limits::SHORTEST_WAIT)))?;
            let mut ack = [0u8; 1];
            (&ours).read_exact(&mut ack)
        });
    match answered {
        Ok(()) => Ok(child),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            end_group(&mut child);
            Err((
                reason::UPGRADE_BUSY,
                anyhow!(
                    "{} didn't say it held the handover within {HOLDER_ANSWER:?}",
                    binary.display()
                ),
            ))
        }
        Err(e) => {
            // Its exit status says why, read before it is reaped, so its
            // group can't be a stranger's yet when it is ended.
            let busy = exited_busy(&child, until);
            end_group(&mut child);
            if busy {
                Err((
                    reason::UPGRADE_BUSY,
                    anyhow!("{} couldn't hold the handover now", binary.display()),
                ))
            } else {
                Err(failed(anyhow!("no word from the holder: {e}")))
            }
        }
    }
}

/// Whether `holder`, gone before it answered, exited [`HOLDER_BUSY`]: its
/// status read without reaping it, waited for until `until` at most.
fn exited_busy(holder: &std::process::Child, until: Instant) -> bool {
    use rustix::process::{WaitId, WaitIdOptions};
    let pid = rustix::process::Pid::from_child(holder);
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    loop {
        match rustix::process::waitid(WaitId::Pid(pid), options) {
            Ok(Some(s)) => return s.exit_status() == Some(HOLDER_BUSY),
            Ok(None) | Err(rustix::io::Errno::INTR) => {}
            Err(_) => return false,
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(HOLDER_POLL);
    }
}

/// Write all of `bytes` to `sock` by `until`. Written without blocking,
/// each wait a poll bounded by what's left: a blocking write's timeout
/// times each sleep inside it, so a reader taking a little at a time would
/// start it over and over.
fn write_until(sock: &UnixStream, bytes: &[u8], until: Instant) -> std::io::Result<()> {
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

/// End `child`, which leads a process group of its own, with everything it
/// started, and reap it.
fn end_group(child: &mut std::process::Child) {
    if let Some(group) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    let _ = child.wait();
}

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
fn read_blob(r: &mut impl Read) -> anyhow::Result<Vec<u8>> {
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

/// Wait until every thread that may hold bytes in flight has parked.
fn wait_parked(shared: &Shared) -> anyhow::Result<()> {
    let until = Instant::now() + PARK_DEADLINE;
    let mut parked = shared.parked.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        let mut want = vec![Who::Acceptor];
        if !shared.pty_done.load(Ordering::SeqCst) {
            want.push(Who::Pty);
        }
        if !shared.waiter_done.load(Ordering::SeqCst) {
            want.push(Who::Waiter);
        }
        want.push(Who::Input);
        for (id, c) in shared
            .conns()
            .iter()
            .filter(|(_, c)| c.role != Role::Lookup)
        {
            want.push(Who::ConnRead(*id));
            if !c.writer_done.load(Ordering::SeqCst) {
                want.push(Who::ConnWrite(*id));
            }
        }
        let missing: Vec<_> = want.into_iter().filter(|w| !parked.contains(w)).collect();
        if missing.is_empty() {
            return Ok(());
        }
        if Instant::now() >= until {
            bail!("not every thread reached a safe point: {missing:?}");
        }
        parked = shared
            .park_cv
            .wait_timeout(parked, PARK_POLL)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

/// `spyc-jar validate-handover`: the blob on standard input; exit 0 and print
/// the proof line if this binary would take over from it.
pub fn validate_stdin() -> anyhow::Result<()> {
    let mut blob = Vec::new();
    std::io::stdin()
        .take(1 << 30)
        .read_to_end(&mut blob)
        .context("read the blob")?;
    let h = handover::decode(&blob)?;
    println!("{PROOF} {:016x} {}", h.cfg.instance, blob.len());
    Ok(())
}

/// `spyc-jar resume-handover`: take over from the jar that just `exec`ed this
/// binary, from the descriptors waiting on standard input.
///
/// Whatever fails after the `exec` holds what crossed (review finding A5):
/// receiving the descriptors and the head included, the descriptors that
/// did come are held, the PTY master among them.
pub fn resume() -> anyhow::Result<()> {
    let mut fds: Vec<OwnedFd> = Vec::new();
    let holder = receive(&mut fds);
    for fd in &fds {
        let _ = rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::CLOEXEC);
    }
    let mut fds = fds.into_iter();
    let pipe = fds.next();
    let blob = holder
        .as_ref()
        .map_err(|e| anyhow!("{e:#}"))
        .and_then(|_| take_blob(pipe));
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

/// The blob, from the pipe the holder writes it into, each read within
/// [`BLOB_WAIT`] of the last that brought bytes.
fn take_blob(pipe: Option<OwnedFd>) -> anyhow::Result<Vec<u8>> {
    fault(Fault::Blob)?;
    let pipe = std::fs::File::from(pipe.context("no blob pipe")?);
    read_blob(&mut ReadBy {
        pipe: &pipe,
        until: Instant::now() + BLOB_WAIT,
    })
}

/// Reads from a pipe that give up at `until`, which every read that brings
/// bytes moves [`BLOB_WAIT`] on.
struct ReadBy<'a> {
    pipe: &'a std::fs::File,
    until: Instant,
}

impl Read for ReadBy<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("the holder sent nothing of the blob for {BLOB_WAIT:?}"),
                ));
            }
            if crate::jar::ready(self.pipe, rustix::event::PollFlags::IN, left) {
                let mut pipe = self.pipe;
                let read = pipe.read(buf);
                if matches!(read, Ok(n) if n > 0) {
                    self.until = Instant::now() + BLOB_WAIT;
                }
                return read;
            }
        }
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
fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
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
    match (std::env::var("SPYC_JAR_RESUME_FAULT").as_deref(), at) {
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
