//! However spyc ends, its terminal is given back: every mode it set is undone, the
//! screen left, nothing drawn after, and the line edited again.

use super::read_back::SPYC;
use super::stalled::{Mcp, flooding, listings};
use super::*;
use rustix::process::Signal;
use rustix::termios::{LocalModes, OutputModes};

/// What sets each mode that spyc sets, and what undoes it.
const MODES: &[(&str, &str)] = &[
    (ALT_SCREEN, "\x1b[?1049l"),
    (BRACKETED_PASTE, "\x1b[?2004l"),
    (KITTY_PUSH, "\x1b[<1u"),
    ("\x1b[?1000h", "\x1b[?1000l"),
    ("\x1b[?1002h", "\x1b[?1002l"),
    ("\x1b[?1006h", "\x1b[?1006l"),
    ("\x1b[?1007h", "\x1b[?1007l"),
    ("\x1b[?2026h", "\x1b[?2026l"),
    ("\x1b[>1p", "\x1b[>0p"),
    ("\x1b[22;0t", "\x1b[23;0t"),
    ("\x1b[?25l", "\x1b[?25h"),
];

fn is_raw(term: &Attached) -> bool {
    use rustix::fs::{Mode, OFlags};
    let tty = term.tty.as_deref().expect("its PTY's name");
    let tty = rustix::fs::open(tty, OFlags::RDWR | OFlags::NOCTTY, Mode::empty()).unwrap();
    let modes = rustix::termios::tcgetattr(&tty).unwrap();
    let line = LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG;
    !(modes.local_modes.contains(line) && modes.output_modes.contains(OutputModes::OPOST))
}

/// `term`'s program has gone, and its terminal is as it was.
fn is_given_back(term: &Attached, how: &str) {
    let text = term.text();
    for (set, undone) in MODES {
        assert!(text.contains(set), "premise: {set:?} is set");
        assert!(
            text.rfind(set) < text.rfind(undone),
            "{how}: {set:?} isn't undone: {text:?}"
        );
    }
    assert!(!is_raw(term), "{how}: it is left raw");
}

fn drawn(dirs: &Dirs, env: &[(&str, &Path)]) -> Attached {
    let spyc = Attached::start_program(dirs, Path::new(SPYC), &[], env);
    spyc.wait_drawn(&dirs.mark());
    spyc.wait_for("the wheel's reports", "\x1b[?1000h");
    assert!(is_raw(&spyc), "premise");
    spyc
}

fn pid(term: &Attached) -> u32 {
    term.child.process_id().expect("its pid")
}

#[test]
fn a_quit_gives_the_terminal_back() {
    let dirs = Dirs::new();
    let mut spyc = drawn(&dirs, &[]);
    spyc.quit_spyc();
    is_given_back(&spyc, "a quit");
}

#[test]
fn a_signal_gives_the_terminal_back() {
    for signal in [Signal::TERM, Signal::HUP] {
        let dirs = Dirs::new();
        let mut spyc = drawn(&dirs, &[]);
        send_signal(pid(&spyc), signal);
        let ended = spyc.exit().exit_code();
        assert_eq!(i32::try_from(ended).unwrap(), 128 + signal.as_raw());
        is_given_back(&spyc, &format!("{signal:?}"));
    }
}

/// A closed window and a logout send more than one.
#[test]
fn two_signals_give_the_terminal_back_once() {
    let dirs = Dirs::new();
    let mut spyc = drawn(&dirs, &[]);
    for signal in [Signal::TERM, Signal::HUP, Signal::TERM, Signal::HUP] {
        send_signal(pid(&spyc), signal);
    }
    let _ = spyc.exit();
    is_given_back(&spyc, "two signals");
    let popped = spyc.text().matches("\x1b[23;0t").count();
    assert_eq!(popped, 1, "the shell's own title is popped with it");
}

/// Stopped from outside, it takes the signal once it goes on, as `kill %1` has it do.
#[test]
fn a_stopped_spyc_ended_gives_the_terminal_back() {
    let dirs = Dirs::new();
    let mut spyc = drawn(&dirs, &[]);
    for signal in [Signal::STOP, Signal::TERM, Signal::CONT] {
        send_signal(pid(&spyc), signal);
    }
    let _ = spyc.exit();
    is_given_back(&spyc, "stopped");
}

/// A program has the terminal, which spyc handed it.
#[test]
fn a_spyc_ended_under_a_foreground_program_gives_the_terminal_back() {
    let dirs = Dirs::new();
    let mut spyc = drawn(&dirs, &[]);
    spyc.type_keys(b";echo HE''LD; while kill -0 $PPID; do sleep 0.05; done 2>/dev/null\r");
    spyc.wait_for("the program has it", "HELD");
    send_signal(pid(&spyc), Signal::TERM);
    let _ = spyc.exit();
    is_given_back(&spyc, "under a program");
}

#[test]
fn a_panic_gives_the_terminal_back() {
    let dirs = Dirs::new();
    let mut spyc = drawn(&dirs, &[("SPYC_PANIC_AT", Path::new("tui.command"))]);
    spyc.type_keys(b":panic-here\r");
    assert_eq!(spyc.exit().exit_code(), 101, "premise: it panicked");
    is_given_back(&spyc, "a panic");
}

/// A `spyc attach` whose terminal hasn't taken what it is being sent gives it back
/// once it has.
#[test]
fn a_client_ended_in_its_write_gives_the_terminal_back() {
    let dirs = Dirs::new();
    let (two, _) = listings(&dirs);
    let (jar, _tab, mut term) = flooding(&dirs, &[("SPYC_END_UNTIMED", Path::new("1"))]);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let stalled = term.stop_reading();
    mcp.fill(&two);
    send_signal(pid(&term), Signal::TERM);
    // Long enough for a client that doesn't wait to have gone.
    std::thread::sleep(Duration::from_millis(100));
    drop(stalled);
    assert_eq!(term.exit().exit_code(), 128 + 15);
    is_given_back(&term, "a client");
    let text = term.text();
    let (_, left) = text.rsplit_once("\x1b[?1049l").unwrap();
    assert!(left.contains("was detached here by SIGTERM"), "{left:?}");
}
