//! Whether a jar may still hold input its program hasn't taken (#2613).
//!
//! A jar holds the input its program's terminal has no room for, and drops it
//! as its owner goes (`docs/JAR_PROTOCOL.md` R21); no frame or description
//! says how much it holds. Two things spyc can see say it. Input a terminal
//! surely holds ([`SURE`]), counted since the jar was last known to hold none
//! (`InputWriter::given`), never waits in a jar. Past that, the terminal and
//! the jar's thread that fills it say it ([`Look`]): a jar that holds any
//! writes as soon as its program has read the terminal down to [`LOW`] bytes,
//! so once the terminal is that empty and the thread has slept on for
//! [`LOOKS`] looks, nothing is coming. Where either can't be read, the jar is
//! taken to hold some, as it is while it is stopped or waits for a processor.
//!
//! The terminal alone doesn't say so. Looks fall where they fall between a
//! program's reads and the jar's writes: a program quicker than its jar can
//! have its terminal empty at every look while the paste goes through, and one
//! slower has it full at every look, on macOS above all, where a terminal
//! holds 1022 bytes and each read has the jar fill it again.
//!
//! Neither can be read of a program on another host, so nothing is said of
//! what its jar has: only input its jar hasn't answered for, at every look,
//! counts.
//!
//! What still waits in spyc's own queue counts with what the jar was given: a
//! jar that answers slowly has had little of what was typed.

use std::time::Duration;

use super::jar::{JarFacts, JarProcess, runs};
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
/// must find nothing coming.
pub const LOOK_EVERY: Duration = Duration::from_millis(5);
const LOOKS: u32 = 20;
/// How many looks a jar gets to be found so before it is taken to hold some.
pub const ENOUGH_LOOKS: u32 = LOOKS * 2;

/// The jar's thread that writes the program's input, as it names it
/// (`spyc_jar`'s `feed_pty`).
const FEEDER: &str = "jar-input";

/// One look at a program's terminal and at its jar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// The program, or its jar, has ended: nothing will read any more.
    Over,
    At {
        /// [`in_terminal`].
        left: Option<u64>,
        /// `None` when the thread can't be read, or isn't found by its name.
        feeder: Option<Feeder>,
    },
}

/// What the thread that fills the terminal is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Feeder {
    /// It waits, and nothing has woken it; never so while its jar is stopped.
    asleep: bool,
    /// Differs once the thread has run: how often it has gone to sleep, or on
    /// macOS its processor time. What it writes is all that has it run.
    ran: u64,
}

impl Look {
    pub(super) fn at(facts: JarFacts) -> Self {
        let ended = |process: Option<JarProcess>| process.is_some_and(|p| !runs(p));
        if ended(facts.program()) || ended(facts.process) {
            return Self::Over;
        }
        Self::At {
            left: facts.program().and_then(in_terminal),
            feeder: facts.process.and_then(|jar| feeder(jar.pid, FEEDER)),
        }
    }

    /// Whether the program's terminal holds input, or may.
    pub(super) const fn may_hold(self) -> bool {
        !matches!(self, Self::Over | Self::At { left: Some(0), .. })
    }
}

/// The looks in a row that found a program's terminal empty and its jar's
/// feeder asleep, not having run since the look before.
#[derive(Default)]
pub struct Looks {
    quiet: u32,
    last: Option<Feeder>,
}

impl Looks {
    /// Count `look`; whether the jar is now known to hold nothing.
    pub fn settled(&mut self, look: Look) -> bool {
        let Look::At { left, feeder } = look else {
            return true;
        };
        let before = std::mem::replace(&mut self.last, feeder);
        self.quiet = match feeder {
            Some(now) if now.asleep && left == Some(0) => {
                if before == feeder {
                    self.quiet + 1
                } else {
                    1
                }
            }
            _ => 0,
        };
        self.quiet >= LOOKS
    }
}

/// Those of `hosts` whose jar may hold input its program hasn't read, by what
/// each is called; on another host, those it is still being sent to. It takes
/// [`LOOKS`] looks for one that has read all of a long paste, and none for one
/// that was sent little.
pub fn unread<'a, T>(hosts: impl Iterator<Item = (T, &'a PtyHost)>) -> Vec<T> {
    let mut hosts: Vec<(T, &PtyHost, Looks, Option<bool>)> = hosts
        .filter(|(_, host)| {
            host.input_outran_terminal()
                || host.input_queued_past_terminal()
                || (host.runs_far() && host.input_writing())
        })
        .map(|(what, host)| (what, host, Looks::default(), None))
        .collect();
    for look in 0..ENOUGH_LOOKS {
        if hosts.iter().all(|(.., unread)| unread.is_some()) {
            break;
        }
        if look > 0 {
            std::thread::sleep(LOOK_EVERY);
        }
        for (_, host, looks, unread) in &mut hosts {
            if unread.is_none() && host.runs_far() {
                *unread = (!host.input_writing()).then_some(false);
            } else if unread.is_none() && host.input_queued_past_terminal() {
                // An empty terminal says nothing of what the jar is yet to get.
                *looks = Looks::default();
            } else if unread.is_none() {
                let look = host.input_look();
                if looks.settled(look) {
                    *unread = Some(false);
                } else if look.may_hold() {
                    *unread = Some(true);
                }
            }
        }
    }
    hosts
        .into_iter()
        .filter_map(|(what, .., unread)| unread.unwrap_or(true).then_some(what))
        .collect()
}

/// How much input waits unread in `program`'s terminal, when more may wait
/// behind it: 0 for [`LOW`] bytes or fewer. One that reads by the line counts
/// only whole lines, and any of those can be all that is counted of a full
/// terminal. `None` when it can't be read.
fn in_terminal(program: JarProcess) -> Option<u64> {
    let tty = terminal_of(program.pid)?;
    let by_the_line = by_the_line(&tty);
    let held = rustix::io::ioctl_fionread(&tty).ok()?;
    Some(if held > LOW || by_the_line { held } else { 0 })
}

fn by_the_line(tty: &std::fs::File) -> bool {
    use rustix::termios::{LocalModes, tcgetattr};
    tcgetattr(tty).is_ok_and(|t| t.local_modes.contains(LocalModes::ICANON))
}

/// Whether the terminal `pid` runs on hands it whole lines; not when it can't be
/// read.
pub fn reads_by_the_line(pid: u32) -> bool {
    terminal_of(pid).is_some_and(|tty| by_the_line(&tty))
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

/// What the thread of `jar` called `name` is at.
#[cfg(target_os = "linux")]
fn feeder(jar: u32, name: &str) -> Option<Feeder> {
    let threads = std::fs::read_dir(format!("/proc/{jar}/task")).ok()?;
    threads.flatten().find_map(|thread| {
        let status = std::fs::read_to_string(thread.path().join("status")).ok()?;
        let said = |key| (status.lines().find_map(|l| l.strip_prefix(key))).map(str::trim);
        if said("Name:") != Some(name) {
            return None;
        }
        Some(Feeder {
            asleep: said("State:")?.starts_with('S'),
            ran: said("voluntary_ctxt_switches:")?.parse().ok()?,
        })
    })
}

/// What the thread of `jar` called `name` is at.
#[cfg(target_os = "macos")]
fn feeder(jar: u32, name: &str) -> Option<Feeder> {
    use libproc::proc_pid::{ListThreads, listpidinfo, pidinfo};
    use libproc::thread_info::ThreadInfo;
    /// `TH_STATE_WAITING` in `mach/thread_info.h`.
    const WAITING: i32 = 3;
    /// Far more threads than a jar has.
    const THREADS: usize = 512;
    let pid = i32::try_from(jar).ok()?;
    let threads = listpidinfo::<ListThreads>(pid, THREADS).ok()?;
    threads.into_iter().find_map(|id| {
        let thread = pidinfo::<ThreadInfo>(pid, id).ok()?;
        let named = thread.pth_name.iter().map(|c| c.cast_unsigned());
        // A stopped jar's threads read as waiting.
        named
            .take_while(|c| *c != 0)
            .eq(name.bytes())
            .then(|| Feeder {
                asleep: thread.pth_run_state == WAITING && !crate::proc_group::stopped(jar),
                ran: thread.pth_user_time + thread.pth_system_time,
            })
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn feeder(_jar: u32, _name: &str) -> Option<Feeder> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn look(left: u64, asleep: bool, ran: u64) -> Look {
        Look::At {
            left: Some(left),
            feeder: Some(Feeder { asleep, ran }),
        }
    }

    /// How many of `looks` it takes to say that the jar holds nothing.
    fn settled_after(looks: impl IntoIterator<Item = Look>) -> Option<usize> {
        let mut seen = Looks::default();
        (looks.into_iter())
            .position(|look| seen.settled(look))
            .map(|n| n + 1)
    }

    /// An empty terminal says that a jar holds nothing only once the thread
    /// that fills it has slept all along: not while it writes between the
    /// looks, not while it is woken and not yet run, and not while its jar is
    /// stopped.
    #[test]
    fn a_terminal_empty_at_every_look_isnt_a_jar_that_holds_nothing() {
        assert_eq!(settled_after((0..100).map(|_| look(0, true, 7))), Some(20));
        assert_eq!(settled_after((0..100).map(|n| look(0, true, n))), None);
        assert_eq!(settled_after((0..100).map(|_| look(0, false, 7))), None);
        assert_eq!(settled_after((0..100).map(|_| look(1, true, 7))), None);
        // One write, or one look at a full terminal, and the count starts again.
        let wrote = (0..100).map(|n| look(0, true, u64::from(n >= 10)));
        assert_eq!(settled_after(wrote), Some(30));
        let full = (0..100).map(|n| look(u64::from(n == 10), true, 7));
        assert_eq!(settled_after(full), Some(31));
    }

    /// What can't be read is taken for unread: the jar's thread (another
    /// user's, or one by another name), or the terminal, which a sleeping
    /// thread may wait on full. An end leaves nothing to read.
    #[test]
    fn what_cant_be_read_is_never_taken_for_empty() {
        let feeder = Some(Feeder {
            asleep: true,
            ran: 7,
        });
        for (left, feeder) in [(Some(0), None), (None, feeder), (None, None)] {
            let look = Look::At { left, feeder };
            assert_eq!(settled_after([look; 100]), None, "{look:?}");
        }
        assert_eq!(settled_after([Look::Over]), Some(1));
    }

    /// A thread's sleep and its having run are read of another by its name,
    /// and looking has it do nothing.
    #[test]
    fn a_thread_is_seen_to_sleep_and_to_have_run() {
        const NAME: &str = "unread-asleep";
        let (tell, told) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name(NAME.into())
            .spawn(move || while told.recv().is_ok() {})
            .unwrap();
        let me = std::process::id();
        let asleep = |but: Option<u64>| {
            let mut found = None;
            crate::patience::until("the thread sleeps", LOOK_EVERY, || {
                found = feeder(me, NAME).filter(|f| f.asleep && Some(f.ran) != but);
                found.is_some()
            });
            found.unwrap()
        };
        // Let it get to its wait.
        std::thread::sleep(Duration::from_millis(100));
        let first = asleep(None);
        for _ in 0..LOOKS {
            std::thread::sleep(LOOK_EVERY);
            assert_eq!(feeder(me, NAME), Some(first), "looked at, it ran");
        }
        tell.send(()).unwrap();
        let next = asleep(Some(first.ran));
        assert!(next.ran > first.ran, "{first:?}, then {next:?}");
        drop(tell);
        thread.join().unwrap();
        assert_eq!(feeder(me, "unread-no-such"), None);
    }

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
            let (master, tty) = crate::pane::pty_host::pty_for_a_test((0, 0)).unwrap();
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
