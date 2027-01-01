//! However spyc ends, its terminal is given back: every mode it set is undone, the
//! screen left, nothing drawn after, and the line edited again.

use super::put_cut_short::{UNDO, end, names, removed, thing};
use super::read_back::{SPYC, pauses};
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
pub fn is_given_back(term: &Attached, how: &str) {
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

/// The keys that hand spyc's terminal to a program, what shows that it has it, and
/// what ends it.
const PROGRAMS: [(&[u8], &str, &[u8]); 2] =
    [(b"X", "HELD", b"\n"), (b"$", "spyc subshell", b"exit\n")];

/// `X` runs a program that has the terminal until a line comes.
fn bind_a_program(dirs: &Dirs) {
    let config = "keymap = [\"map X unix echo HE''LD; read line\"]\n";
    std::fs::write(dirs.home.join(".spycrc.toml"), config).unwrap();
}

/// A program has the terminal, which spyc handed it. The program may outlive spyc, so
/// what spyc wrote is waited for, not the terminal's end.
#[test]
fn a_spyc_ended_while_a_program_has_the_terminal_gives_it_back() {
    for signal in [Signal::TERM, Signal::HUP] {
        for (keys, shown, _) in PROGRAMS {
            let dirs = Dirs::new();
            bind_a_program(&dirs);
            let mut spyc = drawn(&dirs, &[]);
            spyc.type_keys(keys);
            spyc.wait_for("the program has it", shown);
            send_signal(pid(&spyc), signal);
            let mut ended = None;
            eventually("spyc ends", || {
                ended = spyc.child.try_wait().unwrap();
                ended.is_some()
            });
            let status = i32::try_from(ended.unwrap().exit_code()).unwrap();
            assert_eq!(status, 128 + signal.as_raw());
            eventually("the terminal is given back", || {
                let text = spyc.text();
                text[text.rfind(shown).unwrap()..].contains("\x1b[?1049l")
            });
        }
    }
}

/// A signal as a program was started, its terminal not yet all handed over, and in the
/// middle of an undo: the undo is waited for, and leaves nothing.
#[test]
fn a_spyc_ended_as_it_starts_a_program_waits_for_its_undo() {
    const STARTED: &str = "foreground.spawned";
    for (keys, _, end_it) in PROGRAMS {
        let dirs = Dirs::new();
        bind_a_program(&dirs);
        let thing = thing(&dirs, false);
        removed(&dirs, &thing);
        let points = format!("{UNDO},{STARTED}");
        let pauses = pauses(&dirs, &points);
        let env = [
            ("SPYC_PAUSE", Path::new(&points)),
            ("SPYC_PAUSE_DIR", &*pauses),
            ("SPYC_END_UNTIMED", Path::new("1")),
        ];
        let mut spyc = drawn(&dirs, &env);
        spyc.type_keys(b":undo\r");
        let undo = held_at(pauses.join(UNDO));
        spyc.type_keys(keys);
        let started = held_at(pauses.join(STARTED));
        end(&mut spyc, Some(Signal::TERM));
        drop(started);
        spyc.type_keys(end_it);
        // Long enough for a spyc that doesn't wait to have gone.
        std::thread::sleep(Duration::from_millis(300));
        assert!(spyc.child.try_wait().unwrap().is_none(), "it left its undo");
        drop(undo);
        assert_eq!(spyc.exit().exit_code(), 128 + 15);
        assert_eq!(names(&dirs.project), [] as [&str; 0]);
    }
}

/// So does one with a program in an overlay's terminal.
#[test]
fn a_spyc_ended_under_an_overlay_gives_the_terminal_back() {
    let dirs = Dirs::new();
    let mut spyc = drawn(&dirs, &[]);
    spyc.type_keys(b";echo HE''LD; read line\r");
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
    assert!(
        left.contains("was detached here, probably by another terminal"),
        "{left:?}"
    );
}
