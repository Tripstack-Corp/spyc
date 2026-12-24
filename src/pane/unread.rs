//! Whether a jar may still hold input its program hasn't taken (#2613).
//!
//! A jar holds the input its program's terminal has no room for, and drops it
//! as its owner goes (R21 in `docs/JAR_PROTOCOL.md`); no frame or description
//! says how much it holds. Two things spyc can see say it. Input a terminal
//! surely holds ([`SURE`]), counted since the jar was last known to hold none
//! (`InputWriter::given`), never waits in a jar. Past that, the terminal says
//! it: a jar writes as soon as its program has read the terminal down to
//! [`LOW`] bytes, so one that stays that empty for [`LOOKS`] looks has
//! nothing coming. One look doesn't say so: a program that reads in small
//! steps drains its terminal to nothing just before the jar fills it again.

use std::time::Duration;

use super::jar::{JarProcess, runs};
use super::pty_host::PtyHost;

/// Input that a terminal holds, all of it unread, with no writer made to wait:
/// Linux has 4095 bytes in its line discipline and 8 KB on the way there, and
/// macOS 1022 in all.
pub const SURE: usize = if cfg!(target_os = "macos") {
    1000
} else {
    8192
};

/// The most a terminal holds as its writer is let go on: Linux wakes it once a
/// read leaves 128 bytes or fewer, macOS at every read.
const LOW: u64 = 128;

/// How often to look at a program's terminal, and how many looks in a row
/// must find it empty: a jar woken to fill one takes far less.
pub const LOOK_EVERY: Duration = Duration::from_millis(5);
const LOOKS: u32 = 20;

/// The looks in a row that found a program's terminal empty.
#[derive(Default)]
pub struct Looks(u32);

impl Looks {
    /// Count a look that found `left` ([`in_terminal`]); whether the jar is
    /// now known to hold nothing.
    pub const fn settled(&mut self, left: u64) -> bool {
        self.0 = if left == 0 { self.0 + 1 } else { 0 };
        self.0 >= LOOKS
    }
}

/// Those of `hosts` whose jar may hold input its program hasn't read, by what
/// each is called. It takes [`LOOKS`] looks for one that has read all of a
/// long paste, and none for one that was sent little.
pub fn unread<'a, T>(hosts: impl Iterator<Item = (T, &'a PtyHost)>) -> Vec<T> {
    let mut hosts: Vec<(T, &PtyHost, bool)> = hosts
        .filter(|(_, host)| host.input_outran_terminal())
        .map(|(what, host)| (what, host, false))
        .collect();
    for look in 0..LOOKS {
        if hosts.iter().all(|(_, _, unread)| *unread) {
            break;
        }
        if look > 0 {
            std::thread::sleep(LOOK_EVERY);
        }
        for (_, host, unread) in &mut hosts {
            *unread = *unread || host.input_in_terminal() > 0;
        }
    }
    hosts
        .into_iter()
        .filter_map(|(what, _, unread)| unread.then_some(what))
        .collect()
}

/// How much input waits unread in `program`'s terminal, when more may wait
/// behind it: 0 for [`LOW`] bytes or fewer. One that reads by the line counts
/// only whole lines, and any of those can be all that is counted of a full
/// terminal. 0 too once the program has ended, or where this platform can't
/// say.
pub(super) fn in_terminal(program: JarProcess) -> u64 {
    use rustix::termios::{LocalModes, tcgetattr};
    if !runs(program) {
        return 0;
    }
    let Some(tty) = terminal_of(program.pid) else {
        return 0;
    };
    let by_the_line = tcgetattr(&tty).is_ok_and(|t| t.local_modes.contains(LocalModes::ICANON));
    let held = rustix::io::ioctl_fionread(&tty).unwrap_or(0);
    if held > LOW || by_the_line { held } else { 0 }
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

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::fs::{Mode, OFlags};
    use rustix::pty::OpenptFlags;
    use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};

    /// What [`SURE`] says of this platform's terminals: one whose program
    /// reads nothing takes that much with no wait, in keys, in lines and in
    /// blocks, raw or by the line.
    #[test]
    fn a_terminal_holds_what_is_sure_to_fit() {
        for (raw, piece) in [
            (true, &b"k"[..]),
            (true, &[b'x'; 4096]),
            (true, b"echo 100 >> ahead\r"),
            (false, b"echo 100 >> ahead\n"),
        ] {
            let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
            rustix::pty::grantpt(&master).unwrap();
            rustix::pty::unlockpt(&master).unwrap();
            let name = rustix::pty::ptsname(&master, Vec::new()).unwrap();
            let flags = OFlags::RDWR | OFlags::NOCTTY;
            let tty = rustix::fs::open(name.as_c_str(), flags, Mode::empty()).unwrap();
            let mut modes = tcgetattr(&tty).unwrap();
            if raw {
                modes.make_raw();
            }
            // Nothing reads what it would echo.
            modes.local_modes.remove(rustix::termios::LocalModes::ECHO);
            tcsetattr(&tty, OptionalActions::Now, &modes).unwrap();
            rustix::io::ioctl_fionbio(&master, true).unwrap();
            let mut took = 0;
            while took < SURE {
                let next = &piece[..piece.len().min(SURE - took)];
                match rustix::io::write(&master, next) {
                    Ok(n) if n > 0 => took += n,
                    full => panic!(
                        "raw {raw}, {} bytes at a time: it took {took} of {SURE}, then {full:?}",
                        piece.len()
                    ),
                }
            }
        }
    }
}
