//! A host dropped without a shutdown reaps its program (#1915). A program
//! killed and never waited for stays a zombie until spyc exits, and a run
//! that drops thousands of hosts runs out of processes.

use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

use super::PtyHost;
use super::stray_tests::spec;

/// What `pid`, a child of this process, is now.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Running,
    /// Ended and not yet waited for.
    Zombie,
    /// Waited for: no longer a child of this process.
    Reaped,
    Unread(Errno),
}

/// A look that waits for nothing and reaps nothing (`NOWAIT`), so the
/// zombie stays for whatever reaps it.
fn look(pid: Pid) -> Seen {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    match waitid(WaitId::Pid(pid), options) {
        Ok(None) => Seen::Running,
        Ok(Some(_)) => Seen::Zombie,
        Err(Errno::CHILD) => Seen::Reaped,
        Err(e) => Seen::Unread(e),
    }
}

#[test]
fn a_host_dropped_without_a_shutdown_leaves_no_zombie() {
    let host = PtyHost::spawn(super::PtySpec {
        command: "cat",
        ..spec()
    })
    .expect("start cat on a PTY");
    let pid = host
        .process_id()
        .and_then(|p| i32::try_from(p).ok())
        .and_then(Pid::from_raw)
        .expect("cat's pid");
    assert_eq!(look(pid), Seen::Running, "cat runs until the drop");
    drop(host);
    crate::patience::until_seen(
        "the dropped host's program to be reaped",
        Duration::from_millis(10),
        || look(pid) == Seen::Reaped,
        || format!("{:?}", look(pid)),
    );
}
