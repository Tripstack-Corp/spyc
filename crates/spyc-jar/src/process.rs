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

/// The directory process `pid` works in, as the kernel names it; empty when
/// it can't be read (the process has gone, or is no process: 0) or this
/// platform's jar can't say.
#[cfg(target_os = "linux")]
#[must_use]
pub fn cwd_of(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    std::fs::read_link(format!("/proc/{pid}/cwd"))
        .map_or_else(|_| String::new(), |dir| dir.display().to_string())
}

/// The directory process `pid` works in: macOS needs `proc_pidinfo`, which
/// the jar can't call without `unsafe`, so this jar says nothing.
#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn cwd_of(_pid: u32) -> String {
    String::new()
}

/// The command line process `pid` runs, its arguments joined by single
/// spaces, as `describe`'s `program` is; empty when it can't be read, and
/// for a process that has none (a kernel thread, a zombie).
#[cfg(target_os = "linux")]
#[must_use]
pub fn command_of(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    let Ok(line) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
        return String::new();
    };
    let line = line.strip_suffix(&[0]).unwrap_or(&line);
    if line.is_empty() {
        return String::new();
    }
    line.split(|&b| b == 0)
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The command line process `pid` runs: as [`cwd_of`], this jar can't
/// say off Linux.
#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn command_of(_pid: u32) -> String {
    String::new()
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

    /// #2182: a child's directory and command line read as it was started,
    /// and a pid that names no process reads as nothing.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_childs_directory_and_command_read_as_started() {
        use super::{command_of, cwd_of};
        let dir = std::env::temp_dir().canonicalize().expect("the temp dir");
        let mut child = Command::new("sleep")
            .args(["100", "a b"])
            .current_dir(&dir)
            .stdin(Stdio::null())
            .spawn()
            .expect("start sleep");
        let (cwd, command) = (cwd_of(child.id()), command_of(child.id()));
        child.kill().expect("kill sleep");
        child.wait().expect("reap sleep");
        assert_eq!(cwd, dir.display().to_string());
        assert_eq!(command, "sleep 100 a b");
        assert_eq!((cwd_of(0), command_of(0)), (String::new(), String::new()));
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
