//! What a process is asked about another, read so that a 0 the kernel
//! answers stays a number.
//!
//! rustix makes a `Pid` of what `getsid`, `getpgid`
//! and `tcgetsid` answer, and of `SO_PEERCRED`'s pid, without checking it
//! for 0, which no `Pid` holds: a debug build panics on one, and a release
//! build's behaviour is undefined. Linux answers 0 for a kernel thread, and
//! for a session or a peer outside the caller's pid namespace (a jar started
//! in a container's, or under `unshare`). spyc's `pid_guard` keeps those
//! rustix calls out of both crates' production code.

use rustix::process::Pid;

/// The session `pid` is in, as its leader's pid.
///
/// `None` when it can't be read: the process has gone, or this platform can't say. `Some(0)` for a
/// kernel thread, or a session outside this process's pid namespace, which
/// `pid` can't lead.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[must_use]
pub fn session_of(pid: Pid) -> Option<i32> {
    nix::unistd::getsid(Some(nix::unistd::Pid::from_raw(pid.as_raw_nonzero().get())))
        .ok()
        .map(nix::unistd::Pid::as_raw)
}

/// The session `pid` is in: this platform can't say.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[must_use]
pub const fn session_of(_pid: Pid) -> Option<i32> {
    None
}

/// The session whose controlling terminal `tty` is, as its leader's pid.
///
/// A PTY's master answers for its slave. `None` when it has none (its
/// leader has gone), or this platform can't say. `Some(0)` as for
/// [`session_of`].
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[must_use]
pub fn session_of_terminal(tty: impl std::os::fd::AsFd) -> Option<i32> {
    nix::sys::termios::tcgetsid(tty)
        .ok()
        .map(nix::unistd::Pid::as_raw)
}

/// The session whose controlling terminal `tty` is: this platform can't
/// say.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[must_use]
pub fn session_of_terminal(_tty: impl std::os::fd::AsFd) -> Option<i32> {
    None
}

#[cfg(test)]
mod tests {
    use super::session_of;
    use std::process::{Command, Stdio};

    /// A child started plainly is in this process's session and doesn't
    /// lead it.
    #[test]
    fn a_plain_child_is_in_its_parents_session() {
        let me = rustix::process::getpid();
        let mine = session_of(me).expect("this process's session");
        assert!(mine > 0, "this process's session is a process's: {mine}");
        let mut child = Command::new("sleep")
            .arg("100")
            .stdin(Stdio::null())
            .spawn()
            .expect("start sleep");
        let pid = i32::try_from(child.id())
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .expect("a child's pid");
        assert_eq!(session_of(pid), Some(mine), "the child is in this session");
        assert_ne!(
            session_of(pid),
            Some(pid.as_raw_nonzero().get()),
            "and doesn't lead it"
        );
        child.kill().expect("kill sleep");
        child.wait().expect("reap sleep");
    }

    /// On Linux, every process `/proc` lists reads as its `stat` line says,
    /// a kernel thread's 0 among them (CI's runners list kernel threads; a
    /// container's `/proc` may not), never a panic.
    #[cfg(target_os = "linux")]
    #[test]
    fn every_listed_process_reads_as_proc_says() {
        let mut compared = 0;
        for entry in std::fs::read_dir("/proc").expect("/proc").flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<i32>().ok())
                .and_then(rustix::process::Pid::from_raw)
            else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            let Some(said) = stat
                .get(stat.rfind(')').expect("a stat line's name") + 1..)
                .and_then(|rest| rest.split_whitespace().nth(3))
                .and_then(|s| s.parse::<i32>().ok())
            else {
                continue;
            };
            // A process gone between the two reads reads as nothing.
            if let Some(read) = session_of(pid) {
                assert_eq!(read, said, "pid {pid:?}'s session");
                compared += 1;
            }
        }
        assert!(compared > 0, "no process in /proc was compared");
    }
}
