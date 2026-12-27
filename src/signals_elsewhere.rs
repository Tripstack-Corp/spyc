//! The signals that end spyc, kept off a thread for a moment, while it is about to
//! make what their handler must know of to end it. The handler waits for that
//! thread, so it can't run on it. Another of spyc's threads takes the signal.

use std::marker::PhantomData;

/// `SIGTERM` and `SIGHUP` kept off this thread while it lives.
pub struct SignalsElsewhere {
    before: libc::sigset_t,
    /// A mask is its thread's.
    _here: PhantomData<*const ()>,
}

impl SignalsElsewhere {
    pub fn now() -> Self {
        // SAFETY: `sigset_t` is plain data, for which zeroes are a value, and each
        // call is handed sets that live across it. None can fail with these
        // arguments.
        let before = unsafe {
            let mut two: libc::sigset_t = std::mem::zeroed();
            let mut before: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&raw mut two);
            libc::sigaddset(&raw mut two, libc::SIGTERM);
            libc::sigaddset(&raw mut two, libc::SIGHUP);
            libc::pthread_sigmask(libc::SIG_BLOCK, &raw const two, &raw mut before);
            before
        };
        Self {
            before,
            _here: PhantomData,
        }
    }
}

impl Drop for SignalsElsewhere {
    fn drop(&mut self) {
        // SAFETY: `before` is the set `now` had filled in for this thread.
        unsafe {
            let before = &raw const self.before;
            libc::pthread_sigmask(libc::SIG_SETMASK, before, std::ptr::null_mut());
        }
    }
}
