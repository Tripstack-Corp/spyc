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
//!    the holder and reaps it ([`crate::resume`]).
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage};

use crate::handover;
use crate::holder::{HolderWent, holder_went, write_until};
use crate::jar::{Conn, Shared, Who};
use crate::proto::{Msg, Role, reason};
use crate::state::ConnState;
use crate::threads::Unrun;

/// How often an upgrade looks for every thread to have reached its park.
const PARK_POLL: Duration = Duration::from_millis(20);

/// The message that travels with the descriptors.
pub const FDS_TAG: &[u8; 8] = b"SPYCJARF";
/// How long a holder has to say it holds the sockets, with the jar parked.
pub(crate) const HOLDER_ANSWER: Duration = Duration::from_secs(5);
/// A holder's exit status when the machine can't give it what it needs now.
///
/// It goes before it answers (no thread, review finding A2, or no watch on
/// the jar's process for want of a descriptor or memory), and the upgrade
/// is busy (reason 5) rather than failed. A signal that ends the holder
/// before it answers, as an out-of-memory killer's does, makes it busy too
/// (#2070); any other exit before the answer is the binary's failure
/// (reason 7). No other exit of the binary gives it, `cli::WIRE_NOT_SERVED`
/// (an unknown subcommand) above all: a jar reads this status for its whole
/// life, so it is `EX_OSERR`, the binary's alone.
pub const HOLDER_BUSY: i32 = 71;
/// How long the connections have to take their last frames before the
/// handover, all of them together.
pub(crate) const FLUSH_DEADLINE: Duration = Duration::from_secs(1);
pub(crate) const PARK_DEADLINE: Duration = Duration::from_secs(3);
/// The first validation runs while the program is served, so running out
/// costs nothing but the wait: a long backstop, for a cold binary on a
/// loaded machine.
pub(crate) const FIRST_VALIDATION: Duration = Duration::from_secs(30);
/// How long a new binary's copy and its first start may take together,
/// while the program is served: a new file's first `exec` is the slow one
/// (macOS checks it before it first runs), and a copy or start that a hung
/// file system holds is busy by then (#1721). The first validation's own
/// deadline runs from the start.
pub(crate) const FIRST_START: Duration = Duration::from_secs(30);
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
    let _ = RECORD_AT.set(shared.cfg.socket.clone());
    // A step an earlier upgrade gave up on (a copy or a start a file system
    // that hangs holds) still runs: no other starts beside it, so requests
    // asked again and again leave one thread behind at most (#1721).
    if crate::threads::lingering() {
        reply.send(
            shared,
            &Msg::Refused {
                reason: reason::UPGRADE_BUSY,
                why: "upgrade refused: a step an earlier upgrade gave up on still runs".into(),
            },
        );
        return;
    }
    let Some(claim) = Claim::take(shared) else {
        reply.send(
            shared,
            &Msg::Refused {
                reason: reason::UPGRADE_BUSY,
                why: "an upgrade is already under way".into(),
            },
        );
        return;
    };
    let started = {
        let shared = Arc::clone(shared);
        let reply = Arc::clone(reply);
        crate::threads::start_contained("jar-upgrade", move || {
            // A panic here (S16, #1721) unwinds through the claim and the
            // validator or holder it ran, each given back or ended as it
            // drops; the hook has written it down. The requester hears it,
            // unless it has its answer already.
            let answered = AtomicBool::new(false);
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_upgrade(claim, &shared, &reply, &binary, &answered);
            }));
            if let Err(p) = ran
                && !answered.load(Ordering::SeqCst)
            {
                let (reason, err) = panicked(&crate::resume::panic_text(p.as_ref()));
                reply.send(
                    &shared,
                    &Msg::Refused {
                        reason,
                        why: format!("upgrade refused: {err:#}"),
                    },
                );
            }
        })
    };
    // No thread for the upgrade (review finding B1): it is busy, and the
    // claim went with the thread's closure, so the next one may run.
    if let Err(e) = started {
        reply.send(
            shared,
            &Msg::Refused {
                reason: reason::UPGRADE_BUSY,
                why: format!("upgrade refused: no thread for it: {e}"),
            },
        );
    }
}

/// A copy an upgrade made and was busy with, kept for the next request
/// naming the same file (the owner's ruling on refuter round 2's R2): run
/// again when it is still a copy of that file (`store::still_a_copy_of`),
/// so a new file's first run, which macOS checks, is paid once.
struct Kept {
    named: String,
    copy: PathBuf,
    lock: Option<crate::store::CopyLock>,
}

/// The jar's socket, whose record (`record.rs`) says what an upgrade gave
/// up waiting on: set as the first upgrade begins.
static RECORD_AT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Where a step an upgrade waited on stands, for the jar's record.
#[derive(Clone, Copy)]
enum Waited {
    /// The upgrade gave up waiting on it.
    GaveUp,
    /// Given up on, it has finished.
    Finished,
    /// Given up on, it panicked.
    Panicked,
}

impl Waited {
    /// A step given up on that has ended, as `late` hears it.
    const fn landed<T>(late: &Result<T, String>) -> Self {
        match late {
            Ok(_) => Self::Finished,
            Err(_) => Self::Panicked,
        }
    }
}

/// Write in the jar's record that an upgrade gave up waiting on `what`, or
/// that it has since finished or panicked (`step`): a step a file system
/// that hangs holds (the owner's ruling on a hung mount).
fn note_waiting(what: &str, step: Waited) {
    if let Some(socket) = RECORD_AT.get() {
        let line = match step {
            Waited::GaveUp => format!(
                "an upgrade gave up waiting on {what} (a file system that hangs?); it goes on on a thread of its own, and every upgrade is busy until it ends"
            ),
            Waited::Finished => format!(
                "{what}, which an upgrade gave up waiting on, has finished; upgrades may run again"
            ),
            Waited::Panicked => format!(
                "{what}, which an upgrade gave up waiting on, panicked; upgrades may run again"
            ),
        };
        crate::record::note(socket, crate::record::Kind::Note, &line);
    }
}

/// This jar's kept copy: one upgrade runs at a time, so one at most.
static KEPT: std::sync::Mutex<Option<Kept>> = std::sync::Mutex::new(None);

/// The one upgrade a jar runs at a time, held from its request to its end.
/// Dropped, however the upgrade ends (a refusal, a thread the OS refused),
/// it unparks the jar and lets the next request run.
// SPYC-TRAP(jar-upgrade-claim-released): every way out of an upgrade drops
// its `Claim`; a way out that misses the release answers every later
// request "already under way" for the jar's life.
struct Claim(Arc<Shared>);

impl Claim {
    /// The jar's claim, unless an upgrade already holds it.
    fn take(shared: &Arc<Shared>) -> Option<Self> {
        (!shared.upgrade_claimed.swap(true, Ordering::SeqCst)).then(|| Self(Arc::clone(shared)))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let shared = &self.0;
        shared.park_bell.hush();
        shared.upgrading.store(false, Ordering::SeqCst);
        shared.upgrade_claimed.store(false, Ordering::SeqCst);
        shared.wake_parked();
        shared.wake();
    }
}

/// An upgrade's own thread: run it, and on failure unpark everything, let
/// the claim go and tell `reply` why, then remove the copy it made.
fn run_upgrade(claim: Claim, shared: &Shared, reply: &Conn, binary: &str, answered: &AtomicBool) {
    crate::threads::panic_if_asked("jar-upgrade");
    // What the upgrade leaves goes as it ends, however it ends.
    let mut gone = crate::store::Leftovers::default();
    // Declared after `gone`, so a panic's unwinding lets the claim go, the
    // jar unparked, before `gone` is dropped (refuter round 3's blocker).
    let claim = claim;
    let kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner).take();
    // A kept copy of another file goes; one of this file may run again.
    // Either's lock goes with `gone`, after the claim, unless kept again.
    let reusable = kept.and_then(|k| {
        gone.add(&k.copy);
        if let Some(lock) = k.lock {
            gone.hold(&k.copy, lock);
        }
        (k.named == binary).then_some(k.copy)
    });
    let mut copied = None;
    // The blob always has a program (decision M): nothing is copied or run
    // for an upgrade asked before it has started.
    let (why, err) = if shared.child_pid() == 0 {
        (
            reason::UPGRADE_BUSY,
            anyhow!("the program hasn't started: the jar waits for its first owner"),
        )
    } else {
        // The copy and the first start share one deadline, paid while the
        // program is still served.
        let started_by = Instant::now() + FIRST_START;
        match one_file_by(shared, binary, reusable, started_by) {
            Ok(image) => {
                if image.copied {
                    gone.add(&image.path);
                    copied = Some(image.path.clone());
                }
                if let Some(lock) = image.lock {
                    gone.hold(&image.path, lock);
                }
                run(shared, &image.path, started_by)
            }
            Err(e) => e,
        }
    };
    // Review finding A3: a copy made for an upgrade that didn't happen goes;
    // a store entry stays. A busy upgrade's copy is kept, locked, for the
    // next request instead, decided under the claim and before the answer,
    // which a request may follow at once (#1964): no other upgrade can keep
    // its own meanwhile, and this one emptied `KEPT` as it began.
    if why == reason::UPGRADE_BUSY
        && let Some(copy) = copied
    {
        let lock = gone.keep(&copy);
        *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Kept {
            named: binary.to_string(),
            copy,
            lock,
        });
    }
    drop(claim);
    reply.send(
        shared,
        &Msg::Refused {
            reason: why,
            why: format!("upgrade refused: {err:#}"),
        },
    );
    answered.store(true, Ordering::SeqCst);
    // A debug build may hold this thread here, just after the answer.
    crate::pause::at("upgrade-answered");
    // What goes is removed, and the locks let go, after the answer and the
    // claim, which a file system that hangs can then hold neither of
    // (#1721). Such a removal holds this thread alone, and the next
    // request's copy, on the same file system, lingers and keeps every
    // later one busy.
    drop(gone);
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

/// [`one_file`], by `until`: a copy from a file system that hangs is busy
/// then (#1721), and removed if it ever finishes.
fn one_file_by(
    shared: &Shared,
    binary: &str,
    kept: Option<PathBuf>,
    until: Instant,
) -> Result<crate::store::OneFile, (u16, anyhow::Error)> {
    let busy = |e: anyhow::Error| (reason::UPGRADE_BUSY, e);
    let (named, into) = (binary.to_string(), copies_dir(shared));
    let copied = crate::threads::within(
        "jar-copy",
        until,
        move || {
            // A debug build's copy may be held here, as a hung file system
            // would hold it.
            crate::pause::at("upgrade-copying");
            crate::pause::at("upgrade-copied");
            one_file(&named, &into, kept.as_deref())
        },
        {
            let what = format!("reading {binary}");
            move |late: Result<Result<crate::store::OneFile, (u16, anyhow::Error)>, String>| {
                if let Ok(Ok(image)) = &late
                    && image.copied
                {
                    crate::store::remove_copy(&image.path);
                }
                note_waiting(&what, Waited::landed(&late));
            }
        },
    );
    match copied {
        Ok(Some(done)) => done,
        Ok(None) => {
            note_waiting(&format!("reading {binary}"), Waited::GaveUp);
            Err(busy(anyhow!("{binary} wasn't read within {FIRST_START:?}")))
        }
        Err(Unrun::Refused(e)) => Err(busy(anyhow!("no thread to copy {binary}: {e}"))),
        Err(Unrun::Panicked(text)) => Err(panicked(&text)),
    }
}

/// A panic in an upgrade, wherever it is, as its requester hears it: failed
/// (7), which spyc doesn't ask again, since asking again repeats the bug.
pub(crate) fn panicked(text: &str) -> (u16, anyhow::Error) {
    (reason::UPGRADE_FAILED, anyhow!("it panicked: {text}"))
}

/// The one file an upgrade to `binary` runs (decision L, part 1), copied
/// into `copies` for a jar with no store.
fn one_file(
    binary: &str,
    copies: &Path,
    kept: Option<&Path>,
) -> Result<crate::store::OneFile, (u16, anyhow::Error)> {
    let named = Path::new(binary);
    if !named.is_absolute() {
        return Err((reason::INVALID, anyhow!("{binary} isn't an absolute path")));
    }
    let store = crate::store::store_of(&own_image());
    // SPYC-TRAP(jar-upgrade-one-file): every step after this runs the file it
    // returns; looking `named` up again would run whatever is there by then.
    crate::store::one_file(named, store.as_deref(), copies, kept).map_err(|e| {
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

/// Park, validate, hand over and `exec`, the first validator started by
/// `started_by`. Returns only on failure, with its `proto::reason`.
fn run(shared: &Shared, binary: &Path, started_by: Instant) -> (u16, anyhow::Error) {
    match try_run(shared, binary, started_by) {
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
    started_by: Instant,
) -> Result<std::convert::Infallible, (u16, anyhow::Error)> {
    let busy = |e: anyhow::Error| (reason::UPGRADE_BUSY, e);
    let failed = |e: anyhow::Error| (reason::UPGRADE_FAILED, e);
    // A new binary's first run is slow (about 263 ms on macOS for a new
    // file), and one that isn't a jar is refused here: both while the program
    // is still served. The parked validation below is the one that counts.
    crate::validation::validate(
        binary,
        &blob_now(shared)?,
        shared.cfg.instance,
        crate::limits::stretched(crate::limits::Stretch::Validation, FIRST_VALIDATION),
        Some(started_by),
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
    fits(states.len())?;
    let blob = handover::encode_parts(&shared.cfg, shared.child_pid(), &st, &states);
    crate::validation::validate(binary, &blob, shared.cfg.instance, PARKED_VALIDATION, None)?;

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
    let holder = hold(binary, &held, &blob)?;
    // The holder holds the sockets, the `exec` not yet made.
    crate::pause::at("upgrade-held");
    drop(blob_write);
    let mut fds: Vec<BorrowedFd<'_>> =
        vec![blob_read.as_fd(), listener.as_fd(), shared.master.as_fd()];
    fds.extend(outs.iter().map(|s| s.as_fd()));
    let mut space =
        vec![std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(fds.len()))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        holder.end();
        return Err(failed(anyhow!("the descriptors don't fit one message")));
    }
    let pid = holder.child().id().to_be_bytes();
    let iov = [IoSlice::new(FDS_TAG), IoSlice::new(&pid)];
    if let Err(e) = rustix::net::sendmsg(&to_image, &iov, &mut control, crate::jar::NO_SIGNAL) {
        holder.end();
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
    let err = crate::validation::exec_fault().unwrap_or_else(|| {
        Command::new(binary)
            .arg0(name)
            .arg("resume-handover")
            .arg(own_image())
            .stdin(Stdio::from(OwnedFd::from(image_stdin)))
            .exec()
    });
    // The `exec` failed, and std has already put the socketpair on standard
    // input, where it would keep a copy of every descriptor.
    if let Ok(null) = std::fs::File::open("/dev/null") {
        let _ = rustix::stdio::dup2_stdin(&null);
    }
    crate::lock::cross_exec(false);
    holder.end();
    drop(outs);
    drop(conns);
    drop(st);
    Err(crate::validation::exec_failed(binary, &err))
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
/// One with more connections than a handover carries is never made: a new
/// binary would refuse it, and the jar answer rejected (6) for what is only
/// its connections now.
fn blob_now(shared: &Shared) -> Result<Vec<u8>, (u16, anyhow::Error)> {
    let st = shared.lock();
    let states = {
        let conns = shared.conns();
        conn_states(&conns, &carried(&conns))
    };
    fits(states.len())?;
    Ok(handover::encode_parts(
        &shared.cfg,
        shared.child_pid(),
        &st,
        &states,
    ))
}

/// What a jar answers when it has more connections than a handover carries
/// ([`handover::MAX_CONNS`]): busy (5), since connections go, and the jar
/// can upgrade once they have.
pub(crate) const OVER_A_HANDOVER: u16 = reason::UPGRADE_BUSY;

/// Whether `n` connections fit one handover, or [`OVER_A_HANDOVER`].
fn fits(n: usize) -> Result<(), (u16, anyhow::Error)> {
    if n > handover::MAX_CONNS {
        return Err((
            OVER_A_HANDOVER,
            anyhow!("{n} connections, more than a handover carries"),
        ));
    }
    Ok(())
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
) -> Result<Group, (u16, anyhow::Error)> {
    let busy = |e: anyhow::Error| (reason::UPGRADE_BUSY, e);
    let (ours, theirs) = crate::jar::pair().context("socketpair").map_err(busy)?;
    // Its start is inside its deadline.
    let until = Instant::now() + HOLDER_ANSWER;
    let stdio = [
        Stdio::from(OwnedFd::from(theirs)),
        Stdio::null(),
        Stdio::null(),
    ];
    let child = start_by(binary, Start::HOLDER, stdio, until)?.map_err(|e| {
        // The OS that won't start the holder now (no process, descriptor
        // or memory) only defers the upgrade (review finding A2).
        let why = if crate::validation::the_binarys_fault(&e) {
            reason::UPGRADE_FAILED
        } else {
            reason::UPGRADE_BUSY
        };
        let e = anyhow::Error::new(e).context(format!("run {} hold-handover", binary.display()));
        (
            why,
            e.context(format!("{} didn't hold the handover", binary.display())),
        )
    })?;
    // The holder started, the sockets not yet sent: a debug build's pause
    // point.
    crate::pause::at("holder-started");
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
    // The sockets sent, the holder not yet answered: a debug build's pause
    // point, then its fault point.
    crate::pause::at("holder-sent");
    crate::pause::at("holder-answering");
    // A holder that closed its end first is judged as one gone unanswered.
    if let Err(e) = given {
        return Err(ended_unanswered(binary, child, until, &e));
    }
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
            child.end();
            Err((
                reason::UPGRADE_BUSY,
                anyhow!(
                    "{} didn't say it held the handover within {HOLDER_ANSWER:?}",
                    binary.display()
                ),
            ))
        }
        Err(e) => Err(ended_unanswered(binary, child, until, &e)),
    }
}

/// What a holder whose socket ended before it answered (the jar's write or
/// read to it failed) is answered, by how it went (`holder_went`), then
/// ended with its group. Its exit status is read before it is reaped, so its
/// group can't be a stranger's yet when it is ended.
fn ended_unanswered(
    binary: &Path,
    child: Group,
    until: Instant,
    e: &dyn std::fmt::Display,
) -> (u16, anyhow::Error) {
    let went = holder_went(child.child(), until);
    child.end();
    match went {
        HolderWent::Busy => (
            reason::UPGRADE_BUSY,
            anyhow!("{} couldn't hold the handover now", binary.display()),
        ),
        // Not gone by its deadline: it ran out of it, as one that never
        // answers does, whatever it would have exited with.
        HolderWent::NotYet => (
            reason::UPGRADE_BUSY,
            anyhow!(
                "{} didn't say it held the handover within {HOLDER_ANSWER:?}",
                binary.display()
            ),
        ),
        HolderWent::Failed => (
            reason::UPGRADE_FAILED,
            anyhow!(
                "{} didn't hold the handover: no word from the holder: {e}",
                binary.display()
            ),
        ),
    }
}

/// What [`start_by`] starts: the subcommand, the debug pause point before it
/// starts, and the thread that starts it.
#[derive(Clone, Copy)]
pub(crate) struct Start(&'static str, &'static str, &'static str);

impl Start {
    pub(crate) const VALIDATOR: Self = Self(
        "validate-handover",
        "validator-starting",
        "jar-validator-start",
    );
    pub(crate) const HOLDER: Self = Self("hold-handover", "holder-starting", "jar-holder-start");
}

/// Start `binary`'s `what` with `stdio` (its standard input, output and
/// error), leading a process group of its own, by `until`: a start that a
/// file system that hangs holds is busy then (#1721), and ended if it ever
/// starts. The OS's own refusal is the caller's to read. What starts is a
/// [`Group`] from its spawn on, so no way out leaves it running.
pub(crate) fn start_by(
    binary: &Path,
    what: Start,
    stdio: [Stdio; 3],
    until: Instant,
) -> Result<std::io::Result<Group>, (u16, anyhow::Error)> {
    let Start(subcommand, point, thread) = what;
    let path = binary.to_path_buf();
    let started = crate::threads::within(
        thread,
        until,
        move || {
            // A debug build's start may be held here, as a hung file system
            // would hold it.
            crate::pause::at(point);
            let [input, output, errors] = stdio;
            Command::new(path)
                .arg(subcommand)
                .process_group(0)
                .stdin(input)
                .stdout(output)
                .stderr(errors)
                .spawn()
                .map(Group::new)
        },
        {
            let what = format!("the start of {} {subcommand}", binary.display());
            move |late: Result<std::io::Result<Group>, String>| {
                let step = Waited::landed(&late);
                drop(late);
                note_waiting(&what, step);
            }
        },
    );
    match started {
        Ok(Some(spawned)) => Ok(spawned),
        Ok(None) => {
            note_waiting(
                &format!("the start of {} {subcommand}", binary.display()),
                Waited::GaveUp,
            );
            let check = subcommand == Start::VALIDATOR.0;
            Err(crate::validation::start_late(binary, subcommand, check))
        }
        Err(Unrun::Refused(e)) => Err((
            reason::UPGRADE_BUSY,
            anyhow!("no thread to start {} {subcommand}: {e}", binary.display()),
        )),
        Err(Unrun::Panicked(text)) => Err(panicked(&text)),
    }
}

/// A validator or a holder, ended with its group ([`end_group`]) when it
/// drops, a panic's unwinding included (S16, #1721), unless ended already.
pub(crate) struct Group(Option<std::process::Child>);

impl Group {
    pub(crate) const fn new(child: std::process::Child) -> Self {
        Self(Some(child))
    }

    /// End it now.
    pub(crate) fn end(mut self) {
        if let Some(child) = self.0.take() {
            end_group(child);
        }
    }

    pub(crate) const fn child(&self) -> &std::process::Child {
        self.0
            .as_ref()
            .expect("a group not yet ended holds its child")
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(child) = self.0.take() {
            end_group(child);
        }
    }
}

/// End `child`, a validator or a holder, which leads a process group of its
/// own, with everything it started, and reap it. The pid is killed as well
/// as the group: a child that left its group (`setpgid`) isn't in it, and
/// one the kill missed was waited on for good, the upgrade's claim with it
/// (#1721). Until it is reaped its pid, and the group of that number, can
/// be no one else's. The upgrade never waits for the reaping: a child not
/// yet gone is reaped on a thread of its own, which holds nothing, and one
/// the OS gives no thread is left a zombie.
pub(crate) fn end_group(mut child: std::process::Child) {
    if let Some(pid) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    if matches!(child.try_wait(), Ok(None)) {
        let _ = crate::threads::start_contained("jar-reap", move || {
            let _ = child.wait();
        });
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    /// What the jar answers for a holder that ends itself by `signal` (its
    /// name, as `kill` takes it) before it answers, its socket ended. It
    /// leads a process group of its own, as a started holder does, and dumps
    /// no core.
    fn answer_when_ended_by(signal: &str) -> u16 {
        let holder = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("ulimit -c 0; kill -{signal} $$")])
            .process_group(0)
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        let (why, e) = ended_unanswered(
            Path::new("/x/spyc-jar"),
            Group::new(holder),
            until,
            &"the socket ended",
        );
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
