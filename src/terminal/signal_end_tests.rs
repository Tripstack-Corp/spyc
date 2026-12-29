//! A signal ends spyc and its terminal is given back, whatever the terminal and its
//! writer were at. A signal ends the process, so each case runs in one of its own:
//! this test binary again, on a terminal of the test's, running
//! [`a_process_on_a_terminal`] alone.

use std::fs::File;
use std::io::Write as _;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

use libc::{SIGHUP, SIGTERM};
use rustix::io::Errno;
use rustix::termios::{LocalModes, OutputModes, tcgetattr};
use spyc_jar::last_word;

use super::super::{
    own_terminal, restore_on_signal, set_modes, set_raw, stash_restore, terminal_restore_seq,
};
use super::LastWords;
use crate::fork_lock::Fork as _;
use crate::term_out::TermOut;

/// What the process on the terminal does.
const CASE: &str = "SPYC_SIGNAL_END";
/// A folder for what it says apart from its terminal.
const AT: &str = "SPYC_SIGNAL_END_AT";
/// Takes the second away that spyc has to end in: a test of what the terminal is sent,
/// on a machine of any speed.
const UNTIMED: &str = "SPYC_END_UNTIMED";

/// Before anything a case draws.
const BEGIN: &[u8] = b"<begin>";
/// More than any terminal holds unread.
const FRAME: usize = 4 << 20;
/// A program's push of the keyboard's stack, and of the title's.
const PUSHES: &str = "\x1b[>1u\x1b[22;0t";
/// What a client ended by `SIGTERM` leaves said.
const SAID: &str = "taken over";

/// Long enough for a handler that doesn't wait to have ended the process.
const A_WHILE: Duration = Duration::from_millis(100);

/// Not a test of its own: the process that [`OnATerminal`] runs.
#[test]
fn a_process_on_a_terminal() {
    let (Ok(case), Some(at)) = (std::env::var(CASE), std::env::var_os(AT)) else {
        return;
    };
    let at = Path::new(&at);
    if case.starts_with("a client") {
        restore_on_signal(SAID);
    } else {
        stash_restore();
        super::install_signal_handlers();
    }
    set_raw(std::io::stdin()).unwrap();
    let mut out = TermOut::default();
    out.write_all(BEGIN).unwrap();
    out.flush().unwrap();
    crate::term_out::drain();
    match case.as_str() {
        "a frame, then the writer asked" => {
            out.write_all(&vec![b'x'; FRAME]).unwrap();
            out.flush().unwrap();
            let asked = at.join("asked");
            let asks = move || std::fs::write(asked, keeps_them_off().to_string()).unwrap();
            assert!(crate::term_out::frame_waits(asks));
        }
        "a frame under way" | "a frame under way, never cut" => {
            if case.ends_with("never cut") {
                super::CUT_AFTER.store(u32::MAX, Ordering::SeqCst);
            }
            out.write_all(&vec![b'x'; FRAME]).unwrap();
            out.flush().unwrap();
            // The next one waits behind it: one handed over before the writer took this
            // one would be more of this one.
            crate::patience::until(
                "the writer",
                Duration::from_millis(1),
                last_word::is_writing,
            );
            out.write_all(&vec![b'y'; FRAME]).unwrap();
            out.flush().unwrap();
        }
        "a client in a frame that pushes" => {
            super::CUT_AFTER.store(u32::MAX, Ordering::SeqCst);
            std::thread::spawn(|| {
                last_word::keep_the_signals_off();
                let frame = "x".repeat(FRAME) + PUSHES;
                spyc_jar::attach::shows(std::io::stdout(), frame.as_bytes()).unwrap();
            });
            crate::patience::until(
                "the writer",
                Duration::from_millis(1),
                last_word::is_writing,
            );
        }
        "full" => {
            let mut terminal = File::from(own_terminal().unwrap());
            while terminal.write(b"xxxxxxx").is_ok() {}
        }
        "drawing" => {
            std::thread::spawn(move || {
                last_word::keep_the_signals_off();
                loop {
                    out.write_all(&[b'x'; 5000]).unwrap();
                    out.flush().unwrap();
                    crate::term_out::drain();
                }
            });
        }
        "full, and a thread beside it" => {
            let mut terminal = File::from(own_terminal().unwrap());
            while terminal.write(b"xxxxxxx").is_ok() {}
            std::thread::spawn(|| std::thread::sleep(crate::patience::HANG_GUARD));
        }
        "its modes being set" => {
            let (setting, at_it) = std::sync::mpsc::channel();
            let go = at.join("go");
            std::thread::spawn(move || {
                set_modes(|| {
                    setting.send(()).unwrap();
                    let looked = || go.exists();
                    crate::patience::until("go", Duration::from_millis(5), looked);
                    set_raw(std::io::stdin()).unwrap();
                });
            });
            at_it.recv().unwrap();
        }
        "a program about to start" => {
            use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
            let mut program = Command::new("true");
            // SAFETY: `raise` is async-signal-safe.
            unsafe {
                program.pre_exec(|| {
                    libc::raise(SIGTERM);
                    Ok(())
                });
            }
            let ended = program.fork_spawn().unwrap().wait().unwrap();
            assert_eq!(ended.into_raw() >> 8, 128 + SIGTERM);
        }
        "a copy whose helper hasn't read it" => copy_with(UNREAD, at),
        "a copy whose helper stays" => copy_with(STAYS, at),
        _ => {}
    }
    let (over, cut) = (at.join("over"), at.join("cut"));
    let (off, watches) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        last_word::keep_the_signals_off();
        off.send(()).unwrap();
        crate::patience::until("a signal", Duration::from_millis(1), last_word::is_over);
        std::fs::write(over, "").unwrap();
        crate::patience::until("a cut", Duration::from_millis(1), last_word::is_cut);
        std::fs::write(cut, "").unwrap();
    });
    // The handler on that thread would keep it from seeing either.
    watches.recv().unwrap();
    std::fs::write(at.join("ready"), "").unwrap();
    std::thread::sleep(crate::patience::HANG_GUARD);
    panic!("nothing ended it");
}

/// A clipboard helper that reads once its `sleep`, whose pid is in `up`, has ended.
const UNREAD: &str = "echo $$ > helper; sleep 1000 & echo $! > up; wait; cat > got";
/// One that has read all, and stays until its `sleep` has ended.
const STAYS: &str = "cat > got; sleep 1000 & echo $! > up; wait; : > stayed";

/// Copy more than a pipe holds with the clipboard helper `script`, run in `at`,
/// until it is up.
fn copy_with(script: &str, at: &Path) {
    let stub = at.join("helper.sh");
    std::fs::write(&stub, format!("cd '{}'\n{script}\n", at.display())).unwrap();
    std::thread::spawn(move || {
        crate::clipboard::with_clipboard_override(&stub, || {
            let mut copying = std::sync::Arc::<crate::clipboard::helper::Copies>::default().begin();
            let text = std::sync::Arc::new("x".repeat(512 * 1024));
            let _ = crate::clipboard::copy(&text, &mut copying, &mut || {});
        });
    });
    pid_in(&at.join("up"));
}

/// The pid a helper of [`copy_with`] writes to `path`, once it has.
fn pid_in(path: &Path) -> u32 {
    let mut pid = None;
    crate::patience::until("the helper", Duration::from_millis(5), || {
        let up = std::fs::read_to_string(path).unwrap_or_default();
        pid = up.strip_suffix('\n').and_then(|pid| pid.parse().ok());
        pid.is_some()
    });
    pid.unwrap()
}

/// End the `sleep` a helper in `at` waits for, if it is still there.
fn wake(at: &Path) {
    let pid = i32::try_from(pid_in(&at.join("up"))).unwrap();
    // SAFETY: a plain system call, to a program of this test's.
    unsafe { libc::kill(pid, SIGTERM) };
}

/// Whether neither signal comes to this thread.
fn keeps_them_off() -> bool {
    // SAFETY: `sigset_t` is plain data, for which zeroes are a value, and each call is
    // handed a set that lives across it.
    unsafe {
        let mut off: libc::sigset_t = std::mem::zeroed();
        libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &raw mut off);
        [SIGTERM, SIGHUP].map(|signal| libc::sigismember(&raw const off, signal)) == [1, 1]
    }
}

fn is_raw(terminal: &File) -> bool {
    let modes = tcgetattr(terminal).unwrap();
    let line = modes
        .local_modes
        .contains(LocalModes::ICANON | LocalModes::ECHO);
    !(line && modes.output_modes.contains(OutputModes::OPOST))
}

/// A process on a terminal that reads only when the test does.
struct OnATerminal {
    master: OwnedFd,
    /// Kept open, so that the terminal outlives the process.
    slave: File,
    child: Child,
    at: tempfile::TempDir,
    seen: Vec<u8>,
}

impl OnATerminal {
    /// It runs `case`, and is at it.
    fn at(case: &str, untimed: bool) -> Self {
        let (master, slave) = crate::pane::pty_host::pty_for_a_test((0, 0)).unwrap();
        let slave = File::from(slave);
        assert!(!is_raw(&slave), "premise");
        rustix::io::ioctl_fionbio(&master, true).unwrap();
        let at = tempfile::tempdir().unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "terminal::signal_end::tests::a_process_on_a_terminal",
            ])
            .args(["--nocapture", "--test-threads=1"])
            .envs(untimed.then_some((UNTIMED, "1")))
            .env(CASE, case)
            .env(AT, at.path())
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(Stdio::null())
            .fork_spawn()
            .unwrap();
        let mut it = Self {
            master,
            slave,
            child,
            at,
            seen: Vec::new(),
        };
        crate::patience::until("the case begins", Duration::from_millis(5), || {
            it.read();
            it.seen.windows(BEGIN.len()).any(|w| w == BEGIN)
        });
        crate::patience::until("it is at it", Duration::from_millis(5), || {
            it.at.path().join("ready").exists()
        });
        assert!(it.is_raw(), "premise");
        it
    }

    /// Drawing a frame that the terminal hasn't room for, in `case`: some of it has come.
    fn in_a_frame(case: &str, untimed: bool) -> Self {
        let mut it = Self::at(case, untimed);
        crate::patience::until("the frame begins", Duration::from_millis(5), || {
            it.read();
            it.seen.ends_with(b"x")
        });
        it
    }

    /// Wait, the terminal not read, until the process says `what`.
    fn says(&self, what: &str) {
        let said = self.at.path().join(what);
        crate::patience::until(what, Duration::from_millis(5), || said.exists());
    }

    fn is_raw(&self) -> bool {
        is_raw(&self.slave)
    }

    fn signal(&self, signal: libc::c_int) {
        let pid = i32::try_from(self.child.id()).unwrap();
        // SAFETY: a plain system call, to a child not yet reaped.
        unsafe { libc::kill(pid, signal) };
    }

    /// Read one piece of what waits, when any does.
    fn read(&mut self) -> bool {
        let mut buf = [0; 1024];
        match rustix::io::read(&self.master, &mut buf) {
            Ok(n) => self.seen.extend_from_slice(&buf[..n]),
            Err(Errno::AGAIN | Errno::INTR) => return false,
            Err(e) => panic!("the terminal: {e}"),
        }
        true
    }

    /// How it ends, its terminal not read.
    fn ended(&mut self) -> Option<i32> {
        let mut status = None;
        crate::patience::until("it ends", Duration::from_millis(5), || {
            status = self.child.try_wait().unwrap();
            status.is_some()
        });
        status.unwrap().code()
    }

    /// Read until the process has gone and the terminal has shown `end` last, or
    /// nothing more for a while: how it ended, and what it drew before `end`.
    fn read_out(&mut self, end: &str) -> (Option<i32>, Vec<u8>) {
        let mut status = None;
        let mut quiet = 0;
        crate::patience::until("the process ends", Duration::ZERO, || {
            if self.read() {
                quiet = 0;
                return false;
            }
            status = status.or_else(|| self.child.try_wait().unwrap());
            std::thread::sleep(Duration::from_millis(1));
            quiet += u32::from(status.is_some());
            status.is_some() && (self.seen.ends_with(end.as_bytes()) || quiet > 1000)
        });
        let from = self.seen.windows(BEGIN.len()).position(|w| w == BEGIN);
        let drawn = &self.seen[from.unwrap() + BEGIN.len()..];
        let last = &drawn[drawn.len().saturating_sub(200)..];
        let last = String::from_utf8_lossy(last).into_owned();
        let drawn = drawn.strip_suffix(end.as_bytes());
        let drawn = drawn.unwrap_or_else(|| panic!("it isn't given back; the end of it: {last:?}"));
        assert!(!self.is_raw(), "it is left raw");
        (status.unwrap().code(), drawn.to_vec())
    }
}

impl Drop for OnATerminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_signal_gives_a_quiet_terminal_back() {
    for signal in [SIGTERM, SIGHUP] {
        let mut it = OnATerminal::at("quiet", false);
        it.signal(signal);
        assert_eq!(
            it.read_out(&terminal_restore_seq()),
            (Some(128 + signal), vec![])
        );
    }
}

/// The writer is in its write, which the terminal hasn't room for, with the next frame
/// behind it: the terminal is given back once it reads on, and nothing comes after. The
/// frame ends whole, never cut: a cut would keep the next one back by itself.
#[test]
fn a_signal_gives_the_terminal_back_after_a_frame_under_way() {
    for signal in [SIGTERM, SIGHUP] {
        let mut it = OnATerminal::in_a_frame("a frame under way, never cut", true);
        it.signal(signal);
        it.says("over");
        let (status, drawn) = it.read_out(&terminal_restore_seq());
        assert_eq!(status, Some(128 + signal));
        let next = drawn.iter().filter(|b| **b != b'x').count();
        assert_eq!((drawn.len(), next), (FRAME, 0), "and of the next frame");
    }
}

/// A terminal that reads all the while, and frames that keep coming: the signal comes
/// at any moment of one.
#[test]
fn a_signal_gives_a_terminal_being_drawn_on_back() {
    for _ in 0..20 {
        let mut it = OnATerminal::at("drawing", true);
        while it.seen.len() < 1 << 20 {
            it.read();
        }
        it.signal(SIGTERM);
        let (status, drawn) = it.read_out(&terminal_restore_seq());
        assert_eq!(status, Some(128 + SIGTERM));
        assert!(drawn.iter().all(|b| *b == b'x'));
    }
}

/// Its handler would wait there for the thread it stopped.
#[test]
fn a_signal_never_comes_to_the_writer() {
    let mut it = OnATerminal::at("a frame, then the writer asked", true);
    let asked = it.at.path().join("asked");
    crate::patience::until("the writer says", Duration::ZERO, || {
        it.read();
        std::fs::read_to_string(&asked).is_ok_and(|said| !said.is_empty())
    });
    assert_eq!(std::fs::read_to_string(&asked).unwrap(), "true");
}

/// A frame that the terminal is long over ends where it is, so that the rest of the
/// second is the restore's.
#[test]
fn a_long_frame_is_cut_for_the_terminal_to_be_given_back() {
    let mut it = OnATerminal::in_a_frame("a frame under way", true);
    it.signal(SIGTERM);
    it.says("cut");
    let (status, drawn) = it.read_out(&terminal_restore_seq());
    assert_eq!(status, Some(128 + SIGTERM));
    assert!(drawn.iter().all(|b| *b == b'x') && drawn.len() < FRAME);
}

/// Each write goes on where the terminal's room ended the one before.
#[test]
fn a_short_write_cuts_nothing_out() {
    let mut words = LastWords([b"the restore, ", b"and why"]);
    let (mut sent, mut turn) = (Vec::new(), 0);
    let mut tries = 0;
    while !words.said_by(|bytes| {
        turn += 1;
        match turn % 4 {
            0 => Err(Errno::AGAIN),
            1 => Err(Errno::INTR),
            2 => Ok(0),
            _ => {
                let some = &bytes[..bytes.len().min(3)];
                sent.extend_from_slice(some);
                Ok(some.len())
            }
        }
    }) {
        tries += 1;
        assert!(tries < 100, "it doesn't go on: {sent:?}");
    }
    assert_eq!(sent, b"the restore, and why");
}

/// No one is there to take it.
#[test]
fn a_terminal_that_has_gone_is_sent_nothing_more() {
    let mut words = LastWords([b"the restore", b"and why"]);
    let mut tries = 0;
    assert!(words.said_by(|_| {
        tries += 1;
        Err(Errno::IO)
    }));
    assert_eq!(tries, 1);
}

/// No one writes, and the terminal has no room.
#[test]
fn a_signal_gives_a_full_terminal_back_once_it_reads() {
    for signal in [SIGTERM, SIGHUP] {
        let mut it = OnATerminal::at("full", true);
        it.signal(signal);
        std::thread::sleep(A_WHILE);
        let (status, drawn) = it.read_out(&terminal_restore_seq());
        assert_eq!(status, Some(128 + signal));
        assert!(drawn.iter().all(|b| *b == b'x'));
    }
}

/// The second comes to another thread, the first at it: it doesn't begin on it too.
#[test]
fn two_signals_give_a_full_terminal_back_once() {
    let mut it = OnATerminal::at("full, and a thread beside it", true);
    for signal in [SIGTERM, SIGHUP] {
        it.signal(signal);
        std::thread::sleep(A_WHILE);
    }
    let (status, drawn) = it.read_out(&terminal_restore_seq());
    assert_eq!(status, Some(128 + SIGTERM));
    assert!(drawn.iter().all(|b| *b == b'x'));
}

/// Nor does it take over how spyc ends, or start its second again.
#[test]
fn a_second_signal_changes_nothing_of_the_first() {
    let mut it = OnATerminal::at("full, and a thread beside it", false);
    for signal in [SIGTERM, SIGHUP] {
        it.signal(signal);
        std::thread::sleep(A_WHILE);
    }
    assert_eq!(it.ended(), Some(128 + SIGTERM));
}

/// Raw mode that another thread is setting is set before the terminal is given back,
/// never after.
#[test]
fn a_signal_waits_for_the_modes_being_set() {
    let mut it = OnATerminal::at("its modes being set", true);
    it.signal(SIGTERM);
    std::thread::sleep(A_WHILE);
    assert!(it.child.try_wait().unwrap().is_none(), "it didn't wait");
    std::fs::write(it.at.path().join("go"), "").unwrap();
    let (status, _) = it.read_out(&terminal_restore_seq());
    assert_eq!(status, Some(128 + SIGTERM));
    assert!(!it.is_raw(), "it is left raw");
}

/// It is a copy of spyc until its own program begins, with spyc's handler: the terminal
/// is spyc's still.
#[test]
fn a_signal_to_a_program_about_to_start_leaves_the_terminal_as_it_is() {
    let mut it = OnATerminal::at("a program about to start", true);
    while it.read() {}
    assert!(it.seen.ends_with(BEGIN) && it.is_raw());
    it.signal(SIGTERM);
    assert_eq!(it.read_out(&terminal_restore_seq()).0, Some(128 + SIGTERM));
}

/// `spyc attach`'s, which a takeover ends with `SIGTERM`.
#[test]
fn a_client_ended_says_why_on_the_terminal_given_back() {
    let mut it = OnATerminal::at("a client", false);
    it.signal(SIGTERM);
    // Its spyc has shown it nothing: no entry on a stack is spyc's.
    let restore = terminal_restore_seq()
        .replace("\x1b[<1u", "")
        .replace("\x1b[23;0t", "");
    let end = format!("{restore}{SAID}\r\n");
    assert_eq!(it.read_out(&end), (Some(128 + SIGTERM), vec![]));
}

/// The signal comes as the client's writer has a frame under way, whose end pushes on
/// both stacks: the entries are taken off, though none was there when it came.
#[test]
fn a_client_ended_in_a_frame_takes_off_what_that_leaves() {
    let mut it = OnATerminal::in_a_frame("a client in a frame that pushes", true);
    it.signal(SIGTERM);
    it.says("over");
    let end = format!("{}{SAID}\r\n", terminal_restore_seq());
    let (status, drawn) = it.read_out(&end);
    assert_eq!(status, Some(128 + SIGTERM));
    assert!(drawn.ends_with(PUSHES.as_bytes()), "premise");
}

/// A terminal that never reads again holds no spyc: it ends within its second, and the
/// terminal's settings are put back all the same.
#[test]
fn a_terminal_that_never_reads_lets_spyc_end() {
    for (case, begin) in [
        (
            "a frame under way",
            OnATerminal::in_a_frame as fn(&str, bool) -> _,
        ),
        ("full", OnATerminal::at),
    ] {
        let mut it = begin(case, false);
        it.signal(SIGTERM);
        assert_eq!(it.ended(), Some(128 + SIGTERM), "{case}");
        assert!(!it.is_raw(), "{case}: it is left raw");
    }
}

/// A title or an image that the end cut in the middle would take the restore for more of
/// its text.
#[test]
fn the_restore_ends_a_string_cut_short_first() {
    assert!(terminal_restore_seq().starts_with("\x1b\\"));
}

/// A clipboard helper takes the end of its input for the end of the text, so
/// one that spyc hasn't sent all of it ends before spyc does.
#[test]
fn a_signal_ends_a_clipboard_helper_that_has_a_part_of_its_text() {
    for signal in [SIGTERM, SIGHUP] {
        let mut it = OnATerminal::at("a copy whose helper hasn't read it", false);
        let at = it.at.path().to_owned();
        let helper = pid_in(&at.join("helper"));
        it.signal(signal);
        assert_eq!(it.ended(), Some(128 + signal));
        wake(&at);
        crate::patience::until("the helper ends", Duration::from_millis(5), || {
            !crate::sysinfo::pid_alive(helper)
        });
        let got = std::fs::read(at.join("got")).map(|got| got.len());
        assert!(got.is_err(), "it took {got:?} bytes for the text");
    }
}

/// One that has all of its text serves it on, as an X11 one does.
#[test]
fn a_signal_leaves_a_clipboard_helper_that_has_its_text() {
    let mut it = OnATerminal::at("a copy whose helper stays", false);
    let at = it.at.path().to_owned();
    it.signal(SIGHUP);
    assert_eq!(it.ended(), Some(128 + SIGHUP));
    wake(&at);
    crate::patience::until("the helper goes on", Duration::from_millis(5), || {
        at.join("stayed").exists()
    });
}
