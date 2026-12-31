//! A tab's wake at its program's end (#2311). The tab learns of the end
//! from its terminal's close, the reader's EOF, and that can come before
//! the program can be waited for: on macOS the session leader's terminal is
//! revoked during its exit, before the exit is done, and a program that
//! lets go of its terminal runs on for as long as it likes. The loop takes
//! one look at the close, so the status it finds missing stays missing
//! (`may still run`) unless something wakes it again once the program has
//! ended. This does.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustix::process::Pid;
use spyc_jar::child_end;

use super::{Pane, PaneWake};

impl Pane {
    /// Whether the terminal has closed and the program runs on past it, as far
    /// as spyc has seen: closing the tab ends it. A look, which takes its exit
    /// if that has come.
    pub fn outlived_its_terminal(&mut self) -> bool {
        self.host.closed && self.host.outlived_its_terminal()
    }
}

/// Wake with `wake` once `pid`, a child of this process, has ended, unless
/// `stop` is set by then. A program that has ended already, or is no child
/// of this process, gets no wake here: the close's own wake, fired after
/// this returns, finds its status. A stopped one hasn't ended. Nothing is
/// reaped: the tab's own wait takes the status.
pub(super) fn wake_at_end(pid: u32, wake: PaneWake, stop: Arc<AtomicBool>) {
    let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
        return;
    };
    if !matches!(child_end::look(pid), Ok(None)) {
        return;
    }
    let waiter = std::thread::Builder::new()
        .name("spyc-pane-end".into())
        .spawn(move || {
            let _ = child_end::wait(pid);
            if !stop.load(Ordering::Acquire) {
                wake();
            }
        });
    if let Err(e) = waiter {
        crate::spyc_debug!("no thread to wake the loop at a tab's program's end: {e:#}");
    }
}
