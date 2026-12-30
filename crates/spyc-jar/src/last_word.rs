//! The terminal's last word: once a signal is ending the process, its handler has it,
//! and what the process's own writer was sending comes before it or not at all.
//!
//! One thread writes to the terminal, spyc's writer or the attach client's output
//! relay, each through [`write`], and one sets its modes, through [`set_modes`]. The
//! handler, spyc's (`terminal::signal_end`), asks with [`is_ours`] whether it may give
//! the terminal back: from its first ask on neither begins anything more, and each
//! stops for good, and the handler is told yes once what was begun has ended. Atomics
//! alone, so the handler may ask, and nothing here waits for a lock that a thread
//! stopped by the signal could hold.

use std::io;
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};

/// The handler has the last word: nothing is begun.
static OVER: AtomicBool = AtomicBool::new(false);
/// The writer has begun.
static WRITING: AtomicBool = AtomicBool::new(false);
/// The thread that sets the terminal's modes has.
static SETTING: AtomicBool = AtomicBool::new(false);
/// What was begun is to end where it is.
static CUT: AtomicBool = AtomicBool::new(false);

/// How much goes to the terminal in one call: one that waits for the terminal ends once
/// that much was taken, and a cut comes between two.
const PIECE: usize = 4096;

/// How long a descriptor that doesn't block is waited for at a time.
const NO_ROOM: rustix::event::Timespec = rustix::event::Timespec {
    tv_sec: 1,
    tv_nsec: 0,
};

/// One of them at it, until dropped.
struct Begun(&'static AtomicBool);

impl Begun {
    // SeqCst on both flags, here and in `is_ours`: either this sees that it is over or
    // the handler sees that it has begun.
    fn now(at_it: &'static AtomicBool) -> Self {
        at_it.store(true, Ordering::SeqCst);
        let begun = Self(at_it);
        if OVER.load(Ordering::SeqCst) {
            drop(begun);
            stop_for_good();
        }
        begun
    }
}

impl Drop for Begun {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The process is about to end, and this thread goes no further.
pub fn stop_for_good() -> ! {
    loop {
        std::thread::park();
    }
}

/// Write all of `bytes` to the terminal `out`, from the thread that has kept the signals
/// off itself ([`keep_the_signals_off`]). Never returns once the process is ending.
///
/// From the descriptor itself: std's buffer and its lock stay out of it, so a write that
/// waits holds nothing another thread takes.
///
/// # Errors
///
/// The terminal's.
pub fn write(out: impl AsFd, bytes: &[u8]) -> io::Result<()> {
    write_told(out, bytes, |_| (), || false)
}

/// [`write`], with each part of `bytes` `told` once the terminal has taken it: the
/// handler has the last word after both, also where the rest is cut.
///
/// Once it is `leaving`, a descriptor that doesn't block is waited for no longer than
/// [`NO_ROOM`] with nothing taken.
///
/// # Errors
///
/// The terminal's.
pub fn write_told(
    out: impl AsFd,
    bytes: &[u8],
    mut told: impl FnMut(&[u8]),
    leaving: impl Fn() -> bool,
) -> io::Result<()> {
    let begun = Begun::now(&WRITING);
    for piece in bytes.chunks(PIECE) {
        if CUT.load(Ordering::SeqCst) {
            drop(begun);
            stop_for_good();
        }
        write_whole(&out, piece, &mut told, &leaving)?;
    }
    Ok(())
}

/// Set the terminal's modes, as `set` does, with the signals off this thread meanwhile.
/// Never returns once the process is ending.
pub fn set_modes<T>(set: impl FnOnce() -> T) -> T {
    let _begun = Begun::now(&SETTING);
    set()
}

fn write_whole(
    out: impl AsFd,
    mut bytes: &[u8],
    told: &mut impl FnMut(&[u8]),
    leaving: &impl Fn() -> bool,
) -> io::Result<()> {
    use rustix::event::{PollFd, PollFlags, poll};
    while !bytes.is_empty() {
        match rustix::io::write(&out, bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                let (taken, rest) = bytes.split_at(n);
                told(taken);
                bytes = rest;
            }
            Err(rustix::io::Errno::INTR) => {}
            // A descriptor someone else made non-blocking: wait until it
            // takes more.
            Err(rustix::io::Errno::AGAIN) => {
                let mut fds = [PollFd::new(&out, PollFlags::OUT)];
                if poll(&mut fds, Some(&NO_ROOM)) == Ok(0) && leaving() {
                    return Err(rustix::io::Errno::AGAIN.into());
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Keep `SIGTERM` and `SIGHUP` off this thread for good: their handler waits for the
/// writer, so it can't run on it.
pub fn keep_the_signals_off() {
    use nix::sys::signal::{SigSet, SigmaskHow, Signal, pthread_sigmask};
    let two = SigSet::from_iter([Signal::SIGTERM, Signal::SIGHUP]);
    let _ = pthread_sigmask(SigmaskHow::SIG_BLOCK, Some(&two), None);
}

/// For the signal handler: nothing more is begun, and whether what was has ended, so
/// that the terminal is the handler's. Asked again until it is; with `cut`, what was
/// begun ends at the next piece.
pub fn is_ours(cut: bool) -> bool {
    OVER.store(true, Ordering::SeqCst);
    if cut {
        CUT.store(true, Ordering::SeqCst);
    }
    !WRITING.load(Ordering::SeqCst) && !SETTING.load(Ordering::SeqCst)
}

/// Whether the writer has begun, for a test of what comes then.
#[cfg(feature = "test-support")]
pub fn is_writing() -> bool {
    WRITING.load(Ordering::SeqCst)
}

/// Whether the handler has the last word, for a test of what comes then.
#[cfg(feature = "test-support")]
pub fn is_over() -> bool {
    OVER.load(Ordering::SeqCst)
}

/// Whether what was begun is to be cut, for a test of it.
#[cfg(feature = "test-support")]
pub fn is_cut() -> bool {
    CUT.load(Ordering::SeqCst)
}
