//! #2361: closing spyc's terminal types nothing into it. portable-pty's
//! `take_writer` gives a writer that, as it drops, writes a newline and the
//! terminal's end-of-file character (`^D`), and spyc reads that `^D` as Detach:
//! a test that closed the terminal while spyc still read could start a
//! handover.

use super::*;

/// Typed after the writer drops. The terminal keeps the order of what is
/// typed into it, so what its program reads before this is what the drop
/// typed.
const MARK: &[u8] = b"#";

/// The key writer of a terminal [`Spyc::close_terminal`] closes, dropped with
/// the terminal in raw mode, as spyc keeps it: its program reads nothing from
/// the drop.
#[test]
fn dropping_a_closable_terminals_key_writer_types_nothing() {
    use rustix::fs::{Mode, OFlags};
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 30,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let tty = pair.master.tty_name().expect("the PTY's name");
    let program = rustix::fs::open(&tty, OFlags::RDWR | OFlags::NOCTTY, Mode::empty()).unwrap();
    let mut modes = rustix::termios::tcgetattr(&program).unwrap();
    modes.make_raw();
    rustix::termios::tcsetattr(&program, rustix::termios::OptionalActions::Now, &modes).unwrap();
    drop(terminal_keys(&*pair.master, true));
    // Through a plain copy, which types only this whatever `terminal_keys` does.
    std::fs::File::from(own_copy(&*pair.master))
        .write_all(MARK)
        .unwrap();
    let mut read = Vec::new();
    let mut buf = [0u8; 64];
    while !read.ends_with(MARK) {
        let n = rustix::io::read(&program, &mut buf).unwrap();
        assert!(n > 0, "the terminal ended before the mark: {read:02x?}");
        read.extend_from_slice(&buf[..n]);
    }
    let typed = &read[..read.len() - MARK.len()];
    assert!(
        typed.is_empty(),
        "dropping the key writer typed {typed:02x?} into the terminal"
    );
}
