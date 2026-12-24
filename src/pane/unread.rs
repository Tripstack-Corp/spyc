//! Whether a program leaves its terminal full of input it hasn't read (#2613).
//!
//! A jar holds the input its program's terminal has no room for, and drops it
//! as its owner goes (R21 in `docs/JAR_PROTOCOL.md`); no frame or description
//! says how much it holds. The terminal itself does: the jar writes to it for
//! as long as it takes more, so one with room left was given everything, and a
//! full one may have more waiting behind it.

use super::jar::{JarProcess, runs};

/// As much unread input as counts for a full terminal. Linux holds 4095 bytes
/// and macOS 1022, but one that reads by the line doesn't count its last,
/// unfinished line, so both are taken for full somewhat sooner.
pub(super) const FULL: u64 = if cfg!(target_os = "macos") { 700 } else { 3000 };

/// How much input waits in `program`'s terminal, unread. 0 once it has ended,
/// or where this platform can't say.
pub(super) fn in_terminal(program: JarProcess) -> u64 {
    if !runs(program) {
        return 0;
    }
    terminal_of(program.pid)
        .and_then(|tty| rustix::io::ioctl_fionread(tty).ok())
        .unwrap_or(0)
}

/// The terminal `pid` runs on, opened again, never as spyc's own.
fn terminal_of(pid: u32) -> Option<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let (path, device) = terminal_named(pid)?;
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    (tty.metadata().ok()?.rdev() == device).then_some(tty)
}

/// The path of `pid`'s terminal, a PTY, and its device number.
#[cfg(target_os = "linux")]
fn terminal_named(pid: u32) -> Option<(String, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After the name, which may hold anything: state, ppid, pgrp, session,
    // then the terminal, its minor number split around its major one.
    let (_, rest) = stat.rsplit_once(')')?;
    let terminal: u32 = rest.split_whitespace().nth(4)?.parse().ok()?;
    let major = (terminal >> 8) & 0xfff;
    let minor = (terminal & 0xff) | ((terminal >> 12) & 0xf_ff00);
    // A PTY's majors, 256 to each.
    let first = major.checked_sub(136).filter(|m| *m < 8)?;
    let path = format!("/dev/pts/{}", first * 256 + minor);
    Some((path, rustix::fs::makedev(major, minor)))
}

/// The path of `pid`'s terminal, a PTY, and its device number.
#[cfg(target_os = "macos")]
fn terminal_named(pid: u32) -> Option<(String, u64)> {
    use libproc::{bsd_info::BSDInfo, proc_pid::pidinfo};
    let device = pidinfo::<BSDInfo>(i32::try_from(pid).ok()?, 0).ok()?.e_tdev;
    let path = format!("/dev/ttys{:03}", device & 0xff_ffff);
    Some((path, u64::from(device)))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn terminal_named(_pid: u32) -> Option<(String, u64)> {
    None
}
