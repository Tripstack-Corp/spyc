//! A tab's wake at its program's end (#2311). The tab learns of the end
//! from its terminal's close, the reader's EOF, and that can come before
//! the program can be waited for: on macOS the session leader's terminal is
//! revoked during its exit, before the exit is done, and a program that
//! lets go of its terminal runs on for as long as it likes. The loop takes
//! one look at the close, so the status it finds missing stays missing
//! (`[exited ?]`) unless something wakes it again once the program has
//! ended. This does.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustix::io::Errno;
use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

use super::PaneWake;

/// Wake with `wake` once `pid`, a child of this process, has ended, unless
/// `stop` is set by then. A program that has ended already, or is no child
/// of this process, gets no wake here: the close's own wake, fired after
/// this returns, finds its status. Nothing is reaped (`NOWAIT`): the tab's
/// own wait takes the status.
pub(super) fn wake_at_end(pid: u32, wake: PaneWake, stop: Arc<AtomicBool>) {
    let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
        return;
    };
    let ended = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    if !matches!(
        waitid(WaitId::Pid(pid), ended | WaitIdOptions::NOHANG),
        Ok(None)
    ) {
        return;
    }
    let waiter = std::thread::Builder::new()
        .name("spyc-pane-end".into())
        .spawn(move || {
            while matches!(waitid(WaitId::Pid(pid), ended), Err(Errno::INTR)) {}
            if !stop.load(Ordering::Acquire) {
                wake();
            }
        });
    if let Err(e) = waiter {
        crate::spyc_debug!("no thread to wake the loop at a tab's program's end: {e:#}");
    }
}
