//! An upgrade's validation (`JAR_PROTOCOL.md` → "Upgrading: where each check
//! runs", part 2): the new binary is run as `validate-handover` with the blob
//! on its standard input, and must print the proof line for it within a
//! deadline. What its failures answer: only what the binary did rejects it
//! (reason 6), a crash of the validator ([`a_crash`]) among them; the
//! machine's shortages, any other signal that ends the validator and running
//! out of time are busy (reason 5), review finding A2, #2070 and owner ruling
//! 76.6, as is an `exec` of the new binary the machine refuses for now. Its
//! process group ends with it, whatever the outcome (finding A9).

use std::io::{BufRead, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};

use crate::proto::reason;
use crate::upgrade::{OUTPUT_GRACE, PROOF};

/// How often an upgrade looks for the new binary's validation to end.
const VALIDATOR_POLL: Duration = Duration::from_millis(5);

/// What an upgrade answers when its check of the new binary, the
/// validator's start included, runs past its limit: busy (reason 5), the
/// limit kept. It names neither the binary nor a fault in it, since a loaded
/// machine is slow to run a good binary (#1780).
const CHECK_LATE: &str =
    "the check didn't finish in time; the jar runs on, and the upgrade can be tried again";

/// [`CHECK_LATE`], as an upgrade's refusal.
pub fn check_late() -> (u16, anyhow::Error) {
    (reason::UPGRADE_BUSY, anyhow!(CHECK_LATE))
}

/// What an upgrade answers when `binary`'s `subcommand` doesn't start in
/// time: busy (reason 5), and for the validator, the check's start, the
/// check run late ([`check_late`]).
pub fn start_late(binary: &Path, subcommand: &str, check: bool) -> (u16, anyhow::Error) {
    if check {
        return check_late();
    }
    let e = anyhow!("{} {subcommand} didn't start in time", binary.display());
    (reason::UPGRADE_BUSY, e)
}

/// Whether `e`, from copying or starting the new binary, is the binary's
/// own doing: it isn't there, can't be read or run, names an interpreter
/// that can't be run, or isn't a file at all (reason 6). Anything else (no descriptor, no process, no room on the
/// disk, no memory) is the machine's for now, and only defers the upgrade
/// (reason 5): review finding A2. A refusal that is no `io::Error` (not a
/// regular file, too big) is the binary's.
pub fn the_binarys_fault(e: &std::io::Error) -> bool {
    use rustix::io::Errno;
    use std::io::ErrorKind::{
        InvalidFilename, IsADirectory, NotADirectory, NotFound, PermissionDenied,
    };
    matches!(
        e.kind(),
        NotFound | PermissionDenied | NotADirectory | IsADirectory | InvalidFilename
    ) || matches!(Errno::from_io_error(e), Some(Errno::NOEXEC | Errno::LOOP))
        || e.raw_os_error().is_some_and(cant_run_here)
        || bad_interpreter(e)
}

/// Whether `e` is Linux's `ELIBBAD`: the binary names an interpreter that
/// can't be run. The binary's fault, so by the owner's ruling (#2070) a
/// rejected upgrade (reason 6) at its validator's start, and a failed one
/// (reason 7) only at its `exec`.
#[cfg(target_os = "linux")]
fn bad_interpreter(e: &std::io::Error) -> bool {
    rustix::io::Errno::from_io_error(e) == Some(rustix::io::Errno::LIBBAD)
}

/// macOS has no `ELIBBAD`: a binary it can't run is one of
/// [`cant_run_here`]'s.
#[cfg(not(target_os = "linux"))]
const fn bad_interpreter(_: &std::io::Error) -> bool {
    false
}

/// macOS's own refusals of a binary that can never run on this machine:
/// `EBADEXEC` (85), `EBADARCH` (86), `ESHLIBVERS` (87) and `EBADMACHO` (88).
/// std reads them as no kind it knows.
#[cfg(target_os = "macos")]
fn cant_run_here(errno: i32) -> bool {
    (85..=88).contains(&errno)
}

/// Linux says `ENOEXEC` for any other binary it can't run.
#[cfg(not(target_os = "macos"))]
const fn cant_run_here(_errno: i32) -> bool {
    false
}

/// Whether `signal`, which ended a validator or a holder, is its own crash
/// (`SIGSEGV`, `SIGBUS`, `SIGILL`, `SIGABRT`, `SIGFPE`, `SIGSYS`,
/// `SIGTRAP`): the binary's fault, which rejects the upgrade at the
/// validator (reason 6) and fails it at the holder (reason 7). Any other
/// signal, named or not, came from outside it (an out-of-memory killer's, a
/// person's), and only defers the upgrade (reason 5): owner ruling 76.6.
pub fn a_crash(signal: i32) -> bool {
    use rustix::process::Signal;
    [
        Signal::SEGV,
        Signal::BUS,
        Signal::ILL,
        Signal::ABORT,
        Signal::FPE,
        Signal::SYS,
        Signal::TRAP,
    ]
    .iter()
    .any(|s| s.as_raw() == signal)
}

/// What an upgrade whose `exec` of `binary` failed answers, the jar running
/// on: the binary's own fault ([`the_binarys_fault`]) fails it (reason 7),
/// and the machine's refusal for now only defers it (reason 5), as the
/// validator's and the holder's starts are judged (#2070): no memory for the
/// new image (`ENOMEM`), a resource short (`EAGAIN`), no descriptor
/// (`EMFILE`, `ENFILE`), a read that failed (`EIO`), the file busy
/// (`ETXTBSY`).
pub fn exec_failed(binary: &Path, e: &std::io::Error) -> (u16, anyhow::Error) {
    let why = if the_binarys_fault(e) {
        reason::UPGRADE_FAILED
    } else {
        reason::UPGRADE_BUSY
    };
    (why, anyhow!("exec {}: {e}", binary.display()))
}

/// The error a debug build's first upgrade `exec` fails with, once and
/// without running anything, when `SPYC_JAR_EXEC_FAULT` names it (`NOMEM` or
/// `AGAIN`): the machine's refusals, which no test's machine gives at will.
/// A release build has no such hook.
#[cfg(debug_assertions)]
pub fn exec_fault() -> Option<std::io::Error> {
    use rustix::io::Errno;
    use std::sync::atomic::{AtomicBool, Ordering};
    static FAILED: AtomicBool = AtomicBool::new(false);
    let e = match crate::knobs::var("SPYC_JAR_EXEC_FAULT").as_deref() {
        Ok("NOMEM") => Errno::NOMEM,
        Ok("AGAIN") => Errno::AGAIN,
        _ => return None,
    };
    (!FAILED.swap(true, Ordering::SeqCst))
        .then(|| std::io::Error::from_raw_os_error(e.raw_os_error()))
}

#[cfg(not(debug_assertions))]
pub const fn exec_fault() -> Option<std::io::Error> {
    None
}

/// Have `binary` check the blob before anything is handed to it: it must
/// print the proof line for this blob within `deadline`, which covers its
/// exit and its output. The blob goes over a socketpair, not a pipe: a
/// validator that refuses without reading it leaves a write that answers
/// `EPIPE`, never `SIGPIPE`.
///
/// Only what the binary did rejects it (reason 6): it isn't there or can't
/// run, it exits non-zero, it crashes ([`a_crash`]), or it exits 0 without
/// the proof. Running out of time, its proof included, a validator the
/// machine can't start now, and one any other signal ends (an out-of-memory
/// killer's, #2070), make the upgrade busy (reason 5): a loaded machine
/// defers an upgrade and never fails a good binary (review finding A2, owner
/// ruling 76.6). Whatever the outcome, the
/// validator's whole process group is ended (finding A9): a child it left
/// would hold a copy of the blob for as long as it lives.
pub fn validate(
    binary: &Path,
    blob: &[u8],
    instance: u64,
    deadline: Duration,
    started_by: Option<Instant>,
) -> Result<(), (u16, anyhow::Error)> {
    let busy = |e: anyhow::Error| (reason::UPGRADE_BUSY, e);
    let rejected = |e: anyhow::Error| (reason::UPGRADE_REJECTED, e);
    let pair = || crate::jar::pair().context("socketpair").map_err(busy);
    let (blob_ours, blob_theirs) = pair()?;
    let (out_ours, out_theirs) = pair()?;
    let (err_ours, err_theirs) = pair()?;
    // Its start is bounded, by `started_by` or else inside its deadline:
    // one a hung file system holds is busy then (#1721), and ended if it
    // ever starts.
    let start_until = started_by.unwrap_or_else(|| Instant::now() + deadline);
    let stdio = [blob_theirs, out_theirs, err_theirs].map(|s| Stdio::from(OwnedFd::from(s)));
    let child =
        crate::upgrade::start_by(binary, crate::upgrade::Start::VALIDATOR, stdio, start_until)?
            .map_err(|e| unstarted(binary, e))?;
    // The validator runs, its output not yet read.
    crate::pause::at("validating");
    // Shut down when the validation ends, however it ends: a thread still
    // writing the blob or reading the output, for a child of the validator
    // that keeps either open, ends then rather than with that child (S10).
    let ends = Ends([blob_ours, out_ours, err_ours].map(Arc::new));
    let [blob_ours, out, err] = ends.0.clone();
    // A thread the OS refuses (review finding B1) makes the upgrade busy,
    // the validator ended with its group.
    let no_thread = |child: crate::upgrade::Group, e: std::io::Error| {
        child.end();
        busy(anyhow!("no thread to validate {}: {e}", binary.display()))
    };
    let blob_owned = blob.to_vec();
    if let Err(e) = crate::threads::start_contained("jar-blob-in", move || {
        let _ = (&*blob_ours).write_all(&blob_owned);
        let _ = blob_ours.shutdown(std::net::Shutdown::Write);
    }) {
        return Err(no_thread(child, e));
    }
    // Read on threads of their own: a child of the validator may hold either
    // stream open long after the validator has gone.
    let (line_tx, line_rx) = std::sync::mpsc::channel();
    if let Err(e) = crate::threads::start_contained("jar-proof", move || {
        let mut first = String::new();
        let _ = std::io::BufReader::new((&*out).take(4096)).read_line(&mut first);
        let _ = line_tx.send(first);
    }) {
        return Err(no_thread(child, e));
    }
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    if let Err(e) = crate::threads::start_contained("jar-why", move || {
        let mut why = String::new();
        let _ = (&*err).take(4096).read_to_string(&mut why);
        let _ = err_tx.send(why);
    }) {
        return Err(no_thread(child, e));
    }
    // A deadline given apart from the start runs from it.
    let until = match started_by {
        Some(_) => Instant::now() + deadline,
        None => start_until,
    };
    let left = || until.saturating_duration_since(Instant::now());
    // Its exit is seen without reaping it: until it is reaped, its pid can't
    // name another process group, so ending its group reaches no stranger.
    let pid = rustix::process::Pid::from_child(child.child());
    let status = loop {
        use rustix::process::{WaitId, WaitIdOptions};
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        match rustix::process::waitid(WaitId::Pid(pid), options) {
            Ok(Some(s)) => break s,
            Ok(None) | Err(rustix::io::Errno::INTR) => {}
            Err(e) => {
                child.end();
                return Err(busy(anyhow!("wait for {}: {e}", binary.display())));
            }
        }
        if left().is_zero() {
            child.end();
            return Err(check_late());
        }
        std::thread::sleep(VALIDATOR_POLL);
    };
    let answer = if status.exit_status() == Some(0) {
        proved(binary, &line_rx, left(), (instance, blob.len()))
    } else if let Some(signal) = status.terminating_signal() {
        Err(ended_by(binary, signal))
    } else {
        // Its reason, if it has gone with it: a child of the validator may
        // keep the stream open.
        let why = err_rx
            .recv_timeout(left().min(OUTPUT_GRACE))
            .unwrap_or_default();
        Err(rejected(anyhow!(
            "{} rejected the handover: {}",
            binary.display(),
            why.trim()
        )))
    };
    child.end();
    drop(ends);
    answer
}

/// What a validator of `binary` that `signal` ended answers: its own crash
/// ([`a_crash`]) rejects the upgrade (reason 6). Any other signal is the
/// machine's (an out-of-memory killer's), never the jar's, which ends it
/// only once the answer is decided (#2070), and the upgrade is busy
/// (reason 5).
fn ended_by(binary: &Path, signal: i32) -> (u16, anyhow::Error) {
    if a_crash(signal) {
        let e = anyhow!(
            "{} crashed (signal {signal}) as it checked the handover",
            binary.display()
        );
        return (reason::UPGRADE_REJECTED, e);
    }
    let e = anyhow!(
        "{} was ended by signal {signal} as it checked the handover, no crash of its own; the upgrade can be tried again",
        binary.display()
    );
    (reason::UPGRADE_BUSY, e)
}

/// The jar's ends of a validator's standard input, output and error, each
/// shared with the thread that writes or reads it: shut down as the
/// validation ends, which ends those threads.
struct Ends([Arc<UnixStream>; 3]);

impl Drop for Ends {
    fn drop(&mut self) {
        for end in &self.0 {
            let _ = end.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Why `binary`'s validator didn't start: its own fault (reason 6), an
/// interpreter it names that can't be run ([`bad_interpreter`]) among them,
/// or the machine's for now (reason 5).
fn unstarted(binary: &Path, e: std::io::Error) -> (u16, anyhow::Error) {
    let why = if the_binarys_fault(&e) {
        reason::UPGRADE_REJECTED
    } else {
        reason::UPGRADE_BUSY
    };
    let e = anyhow::Error::new(e).context(format!("run {} validate-handover", binary.display()));
    (why, e)
}

/// Whether a validator that exited 0 proved the blob of `(instance, len)`:
/// its proof line, or the end of its output, read within `left`. A child
/// of the validator may hold its output open, and a line not there yet is no
/// line refused: running out of time is busy ([`check_late`]).
fn proved(
    binary: &Path,
    line: &std::sync::mpsc::Receiver<String>,
    left: Duration,
    (instance, len): (u64, usize),
) -> Result<(), (u16, anyhow::Error)> {
    match line.recv_timeout(left) {
        Ok(line) if proves(&line, instance, len) => Ok(()),
        Ok(line) => Err((
            reason::UPGRADE_REJECTED,
            anyhow!(
                "{} exited without proving it took the handover (it printed {:?})",
                binary.display(),
                line.trim()
            ),
        )),
        Err(_) => Err(check_late()),
    }
}

/// Whether `line` is the proof line for the blob of `instance` and `len`
/// bytes. A later validator may add fields after these three.
pub fn proves(line: &str, instance: u64, len: usize) -> bool {
    let mut f = line.split_whitespace();
    f.next() == Some(PROOF)
        && f.next() == Some(crate::cli::instance_word(instance).as_str())
        && f.next() == Some(len.to_string().as_str())
}

/// The most of a blob a validator reads.
const MAX_READ: usize = 1 << 30;

/// How long a validator's input may be silent before the validator looks
/// whether it has the whole blob, and at its input afresh.
const SILENCE: Duration = Duration::from_millis(100);

/// `spyc-jar validate-handover`: the blob on standard input; exit 0 and print
/// the proof line if this binary would take over from it.
pub fn validate_stdin() -> anyhow::Result<()> {
    let blob = blob_from(&std::io::stdin()).context("read the blob")?;
    let h = crate::handover::decode(&blob)?;
    println!(
        "{PROOF} {} {}",
        crate::cli::instance_word(h.cfg.instance),
        blob.len()
    );
    Ok(())
}

/// The blob on `input`: what comes before its end, or before a [`SILENCE`]
/// once that is a whole blob. On macOS a read that waits as the jar shuts its
/// side can miss the end and wait for good (#1998), so nothing waits in a
/// read: each poll sees the input as it is then. The start of a blob is never
/// a whole one, and one taken for whole before a late byte came is refused by
/// the jar, whose proof line has another length ([`proves`]).
fn blob_from(input: &impl AsFd) -> std::io::Result<Vec<u8>> {
    let mut blob = Vec::new();
    let mut buf = vec![0u8; 64 << 10];
    while blob.len() < MAX_READ {
        if !crate::jar::ready(input, rustix::event::PollFlags::IN, SILENCE) {
            if crate::handover::validate(&blob).is_ok() {
                break;
            }
            continue;
        }
        let room = buf.len().min(MAX_READ - blob.len());
        match rustix::io::read(input, &mut buf[..room]) {
            Ok(0) => break,
            Ok(n) => blob.extend_from_slice(&buf[..n]),
            Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(blob)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review finding A2: a start or copy short of a descriptor, a process,
    /// memory or room is the machine's for now (busy); a binary that isn't
    /// there or can never run is its own (rejected).
    #[test]
    fn a_shortage_is_the_machines_and_a_binary_that_cant_run_is_its_own() {
        use rustix::io::Errno;
        let e = |n: Errno| std::io::Error::from_raw_os_error(n.raw_os_error());
        for n in [
            Errno::MFILE,
            Errno::NFILE,
            Errno::AGAIN,
            Errno::NOMEM,
            Errno::NOSPC,
            Errno::IO,
        ] {
            assert!(!the_binarys_fault(&e(n)), "{n:?} is the machine's");
        }
        for n in [
            Errno::NOENT,
            Errno::ACCESS,
            Errno::PERM,
            Errno::NOEXEC,
            Errno::LOOP,
            Errno::NOTDIR,
            Errno::ISDIR,
            Errno::NAMETOOLONG,
        ] {
            assert!(the_binarys_fault(&e(n)), "{n:?} is the binary's");
        }
        #[cfg(target_os = "linux")]
        assert!(
            the_binarys_fault(&e(Errno::LIBBAD)),
            "ELIBBAD is the binary's"
        );
        #[cfg(target_os = "macos")]
        for n in 85..=88 {
            let err = std::io::Error::from_raw_os_error(n);
            assert!(the_binarys_fault(&err), "macOS's {n} is the binary's");
        }
    }

    /// #2070: an upgrade's `exec` the machine refuses for now is busy (5);
    /// one its binary can never pass fails the upgrade (7).
    #[test]
    fn an_exec_the_machine_refuses_is_busy_and_one_the_binary_fails_is_failed() {
        use rustix::io::Errno;
        let answer = |n: Errno| {
            let e = std::io::Error::from_raw_os_error(n.raw_os_error());
            exec_failed(Path::new("/x/spyc-jar"), &e).0
        };
        for n in [
            Errno::NOMEM,
            Errno::AGAIN,
            Errno::MFILE,
            Errno::NFILE,
            Errno::IO,
            Errno::TXTBSY,
        ] {
            assert_eq!(answer(n), reason::UPGRADE_BUSY, "{n:?} is the machine's");
        }
        for n in [Errno::NOENT, Errno::ACCESS, Errno::NOEXEC] {
            assert_eq!(answer(n), reason::UPGRADE_FAILED, "{n:?} is the binary's");
        }
        #[cfg(target_os = "linux")]
        assert_eq!(
            answer(Errno::LIBBAD),
            reason::UPGRADE_FAILED,
            "ELIBBAD is the binary's"
        );
    }

    /// A validator that can't start: the binary's faults reject the upgrade
    /// (6), an interpreter that can't be run among them (#2070), and the
    /// machine's for now make it busy (5). Never failed (7) there.
    #[test]
    fn a_validator_that_cant_start_answers_by_whose_fault_it_is() {
        use rustix::io::Errno;
        let answer = |n: Errno| {
            let e = std::io::Error::from_raw_os_error(n.raw_os_error());
            unstarted(Path::new("/x/spyc-jar"), e).0
        };
        #[cfg(target_os = "linux")]
        assert_eq!(answer(Errno::LIBBAD), reason::UPGRADE_REJECTED, "ELIBBAD");
        for n in [Errno::NOEXEC, Errno::NOENT, Errno::ACCESS] {
            assert_eq!(answer(n), reason::UPGRADE_REJECTED, "{n:?}");
        }
        assert_eq!(answer(Errno::NOMEM), reason::UPGRADE_BUSY, "ENOMEM");
    }

    /// A directory of its own for a test's stub validators, removed when it
    /// drops.
    struct Stubs(std::path::PathBuf);

    impl Stubs {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("jar-validator-{name}-{nanos}"));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// What `validate` answers for a validator that ends itself by
        /// `signal` (its name, as `kill` takes it) as it starts. No core is
        /// dumped.
        fn answer_when_ended_by(&self, signal: &str) -> u16 {
            use std::os::unix::fs::PermissionsExt;
            let stub = self.0.join(format!("ended-by-{signal}"));
            std::fs::write(
                &stub,
                format!("#!/bin/sh\nulimit -c 0\nkill -{signal} $$\n"),
            )
            .unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
            match validate(&stub, b"blob", 1, Duration::from_secs(30), None) {
                Ok(()) => panic!("a validator SIG{signal} ended was taken for one that proved"),
                Err((why, e)) => {
                    eprintln!("SIG{signal}: reason {why}: {e:#}");
                    why
                }
            }
        }
    }

    impl Drop for Stubs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Owner ruling 76.6: a validator that crashes (`SIGSEGV`, `SIGBUS`,
    /// `SIGILL`, `SIGABRT`, `SIGFPE`, `SIGSYS`, `SIGTRAP`) failed by its own
    /// doing, and rejects the upgrade (6).
    #[test]
    fn a_validator_that_crashes_rejects_the_upgrade() {
        let stubs = Stubs::new("crash");
        let wrong: Vec<String> = ["SEGV", "BUS", "ILL", "ABRT", "FPE", "SYS", "TRAP"]
            .into_iter()
            .map(|s| (s, stubs.answer_when_ended_by(s)))
            .filter(|&(_, why)| why != reason::UPGRADE_REJECTED)
            .map(|(s, why)| format!("SIG{s} answered {why}"))
            .collect();
        assert!(wrong.is_empty(), "a crash is rejected (6): {wrong:?}");
    }

    /// Owner ruling 76.6: any other signal that ends a validator, named
    /// (`SIGTERM`, `SIGKILL`, an out-of-memory killer's) or not (`SIGUSR1`),
    /// is the machine's doing, and the upgrade is busy (5).
    #[test]
    fn a_validator_any_other_signal_ends_is_busy() {
        let stubs = Stubs::new("other");
        for s in ["TERM", "KILL", "USR1"] {
            assert_eq!(
                stubs.answer_when_ended_by(s),
                reason::UPGRADE_BUSY,
                "SIG{s} is busy (5)"
            );
        }
    }
}
