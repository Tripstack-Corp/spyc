//! Reading the rest of a frame whose first byte is in, for a thread that may
//! come to want it no more (#2588).
//!
//! A frame is read whole or its connection is done with (SPYC-TRAP
//! `jar-frame-whole`), so the read has a long limit, and a jar that stops
//! partway through one holds its reader that long. A tab's
//! start says while it is wanted ([`while_wanted`]): one no longer wanted
//! gives the frame up, and the connection with it.

use std::cell::RefCell;
use std::io::{self, Read};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How often a read of a frame's rest asks whether it is still wanted.
const ASK_EVERY: Duration = Duration::from_millis(100);

type Wanted = Rc<dyn Fn() -> bool>;

thread_local! {
    static WANTED: RefCell<Option<Wanted>> = const { RefCell::new(None) };
}

/// Every client on this thread reads a frame's rest only while `wanted` says
/// so, until what this returns drops.
#[must_use]
pub fn while_wanted(wanted: impl Fn() -> bool + 'static) -> Asking {
    Asking(WANTED.replace(Some(Rc::new(wanted))))
}

/// Where this thread's reads are wanted only for as long as something says so, they
/// are while `too` does as well, until what this returns drops.
#[must_use]
pub fn while_wanted_too(too: impl Fn() -> bool + 'static) -> Asking {
    let before = WANTED.with_borrow(Clone::clone);
    let either = before
        .clone()
        .map(|wanted| -> Wanted { Rc::new(move || wanted() || too()) });
    WANTED.set(either);
    Asking(before)
}

/// Whether this thread was given a [`while_wanted`] to ask.
#[must_use]
pub fn may_be_unwanted() -> bool {
    WANTED.with_borrow(Option::is_some)
}

/// Whether what this thread does is still wanted, as [`while_wanted`]'s
/// `wanted` says; it is where there is none.
#[must_use]
pub fn still_wanted() -> bool {
    // Asked with nothing borrowed: it may ask a jar of its own.
    let wanted = WANTED.with_borrow(Clone::clone);
    wanted.is_none_or(|wanted| wanted())
}

/// [`while_wanted`]'s hold on this thread's reads.
pub struct Asking(Option<Wanted>);

impl Drop for Asking {
    fn drop(&mut self) {
        WANTED.set(self.0.take());
    }
}

/// The socket's timeout for a frame's rest that may take `limit`.
pub(super) fn slice(limit: Duration) -> Duration {
    if WANTED.with_borrow(Option::is_some) {
        limit.min(ASK_EVERY)
    } else {
        limit
    }
}

/// `read`, whose timeout is [`slice`]'s, read on past each one until `until`
/// while this thread's reads are wanted.
pub(super) struct Rest<'a, R> {
    pub read: &'a mut R,
    pub until: Instant,
}

impl<R: Read> Read for Rest<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let e = match self.read.read(buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    e
                }
                read => return read,
            };
            // Asked with nothing borrowed: it may ask a jar of its own.
            let Some(wanted) = WANTED.with_borrow(Clone::clone) else {
                return Err(e);
            };
            if Instant::now() >= self.until || !wanted() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the jar stopped partway through a message",
                ));
            }
        }
    }
}
