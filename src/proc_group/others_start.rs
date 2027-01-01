//! When a macOS process of another user's started, and its terminal. `libproc`
//! answers `EPERM` of one, as of a tab's program behind `sudo`; `sysctl`'s
//! `KERN_PROC_PID` tells any user, from the same stored start. Without it a pid
//! that another user's process has since couldn't be told from the program saved,
//! and its tab would be held for as long as that process runs. Nor could its
//! terminal be seen to be empty, and each key typed there would count as unread
//! (`pane::unread`).

use libproc::bsd_info::BSDInfo;

/// The length of the kernel's `struct kinfo_proc`, which `libc` doesn't define.
/// An answer of any other length isn't read.
const LEN: usize = 648;
/// Where `kp_proc.p_starttime` is in it: seconds in 8 bytes, then microseconds
/// in 4.
const SECS: usize = 0;
const USECS: usize = 8;
/// Where `kp_proc.p_stat` is, one byte.
const STAT: usize = 36;
/// Where `kp_proc.p_pid` is.
const PID: usize = 40;
/// Where `kp_eproc.e_tdev` is, 4 bytes.
const TDEV: usize = 572;
/// `SZOMB`, from `<sys/proc.h>`.
const SZOMB: u8 = 5;

/// What the kernel says of a pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Told {
    /// It started then: seconds since the epoch and microseconds.
    At(u64, u64),
    /// No process has it, or one that has ended.
    Gone,
    /// Nothing that can be read.
    Unread,
}

/// What `libproc` tells of `pid`, or the `errno` it answers.
pub(super) fn by_libproc(pid: i32) -> Result<BSDInfo, i32> {
    #[cfg(test)]
    if super::ANOTHERS
        .get()
        .is_some_and(|its| i32::try_from(its) == Ok(pid))
    {
        return Err(rustix::io::Errno::PERM.raw_os_error());
    }
    libproc::proc_pid::pidinfo::<BSDInfo>(pid, 0).map_err(|why| super::errno_in(&why))
}

/// The device number of the terminal `pid` runs on.
pub fn terminal_device(pid: u32) -> Option<u32> {
    let pid = i32::try_from(pid).ok()?;
    by_libproc(pid).map_or_else(
        |_| {
            let told = by_sysctl(pid)?;
            Some(u32::from_ne_bytes(bytes(of_it(&told, pid)?, TDEV)?))
        },
        |info| Some(info.e_tdev),
    )
}

/// When `pid` started, as `sysctl` tells it.
pub(super) fn start_of(pid: i32) -> Told {
    by_sysctl(pid).map_or(Told::Unread, |told| parse(&told, pid))
}

/// The kernel's answer of `pid`: empty for no process.
fn by_sysctl(pid: i32) -> Option<Vec<u8>> {
    let mut asked = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    let mut buf = [0u8; LEN];
    let mut len = buf.len();
    // SAFETY: `asked` holds the 4 numbers it is said to; `buf` is writable for
    // `len` bytes; `&raw mut len` points at a live, initialized `usize` nothing
    // else borrows during the call, which sysctl reads as the room in `buf` and
    // sets to the bytes it wrote; the new value is null with length 0, so nothing
    // is set.
    let rc = unsafe {
        libc::sysctl(
            asked.as_mut_ptr(),
            4,
            buf.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    buf.get(..len).filter(|_| rc == 0).map(<[u8]>::to_vec)
}

/// `told`, when it is a whole answer, and of `pid`.
fn of_it(told: &[u8], pid: i32) -> Option<&[u8]> {
    let of_it = told.len() == LEN && i32::from_ne_bytes(bytes(told, PID)?) == pid;
    of_it.then_some(told)
}

/// What `told`, the kernel's answer of `pid`, says.
fn parse(told: &[u8], pid: i32) -> Told {
    if told.is_empty() {
        return Told::Gone;
    }
    let read = || {
        let told = of_it(told, pid)?;
        let secs = u64::try_from(i64::from_ne_bytes(bytes(told, SECS)?)).ok()?;
        let usecs = u64::try_from(i32::from_ne_bytes(bytes(told, USECS)?)).ok()?;
        Some((secs, usecs, told[STAT]))
    };
    match read() {
        Some((_, _, SZOMB)) => Told::Gone,
        Some((secs, usecs, _)) => Told::At(secs, usecs),
        None => Told::Unread,
    }
}

fn bytes<const N: usize>(told: &[u8], at: usize) -> Option<[u8; N]> {
    told.get(at..)?.first_chunk().copied()
}

#[cfg(test)]
mod tests {
    use super::{LEN, PID, SECS, STAT, SZOMB, Told, USECS, parse, start_of, terminal_device};
    use crate::fork_lock::Fork;

    /// Both reads give one start, so a program saved while it was this user's is
    /// the same once it is another's.
    #[test]
    fn it_is_the_start_libproc_reads() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .fork_spawn()
            .expect("sleep starts");
        let pid = i32::try_from(child.id()).unwrap();
        let info = libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(pid, 0);
        let told = start_of(pid);
        let _ = child.kill();
        let _ = child.wait();
        let info = info.expect("premise: its start reads");
        assert_eq!(told, Told::At(info.pbi_start_tvsec, info.pbi_start_tvusec));
        assert_eq!(start_of(pid), Told::Gone);
    }

    /// So do both of its terminal, or of its having none.
    #[test]
    fn it_is_the_terminal_libproc_reads() {
        let me = std::process::id();
        let own = terminal_device(me);
        super::super::ANOTHERS.set(Some(me));
        let anothers = terminal_device(me);
        super::super::ANOTHERS.set(None);
        assert!(own.is_some(), "premise: libproc tells of its own");
        assert_eq!(anothers, own);
    }

    #[test]
    fn an_answer_that_isnt_of_the_process_is_not_read() {
        let mut told = [0u8; LEN];
        told[SECS..SECS + 8].copy_from_slice(&1_700_000_000_i64.to_ne_bytes());
        told[USECS..USECS + 4].copy_from_slice(&12_i32.to_ne_bytes());
        told[PID..PID + 4].copy_from_slice(&42_i32.to_ne_bytes());
        told[STAT] = 2;
        assert_eq!(parse(&told, 42), Told::At(1_700_000_000, 12));
        assert_eq!(parse(&told, 43), Told::Unread, "another's");
        assert_eq!(parse(&told[..LEN - 1], 42), Told::Unread, "in part");
        assert_eq!(parse(&[], 42), Told::Gone, "no process");
        told[STAT] = SZOMB;
        assert_eq!(parse(&told, 42), Told::Gone, "a zombie");
    }
}
