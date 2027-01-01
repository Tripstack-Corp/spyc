//! The terminal of a session taken to another (`spyc attach -d`), or of a spyc
//! that ends (`terminal::restore_screen`, #2860), put back as it was before spyc
//! without waiting for it to read: it may be one whose SSH link hangs, which
//! looks alive from here. Its writer thread may be stuck in
//! a write, which on Linux holds every other write to the terminal off, so
//! what waits in the terminal is dropped until that write is done.

use std::io;
use std::time::{Duration, Instant};

use rustix::termios::{QueueSelector, tcflush};

use super::{KEY_EVENT_TYPES_ON, ORIGINAL_TERMIOS, Ordering, RESTORE_OUT, record_mouse_capture};
use crate::term_out;

/// How long a terminal has to take what spyc had written.
const CATCH_UP: Duration = Duration::from_secs(1);
/// How long one that didn't is tried for, and how often.
const TRIED_FOR: Duration = Duration::from_secs(3);
const TRY_EVERY: Duration = Duration::from_millis(20);

/// Leave the terminal saying `said`, and that what was typed at it wasn't
/// kept when it wasn't: `typed`, or input waits there that the shell would
/// read. After it nothing of spyc's reaches the terminal.
pub fn leave(said: &str, typed: bool) {
    record_mouse_capture(false);
    KEY_EVENT_TYPES_ON.store(false, Ordering::Relaxed);
    let caught_up = term_out::drained_within(CATCH_UP);
    term_out::abandon();
    let typed = typed || input_waits();
    super::stranded::drop_unread();
    let until = Instant::now() + TRIED_FOR;
    if !caught_up {
        make_room(until);
    }
    let mut last = last_words(caught_up, &super::held_images::delete_all());
    last.push_str(said);
    last.push_str("\r\n");
    if typed {
        last.push_str("spyc: what was being typed here as it went wasn't kept\r\n");
    }
    put(last.as_bytes(), until);
    modes_as_before();
    crate::stderr_capture::without_terminal();
}

/// Put back a terminal that hasn't taken what spyc wrote in the time it was
/// given: what it hasn't read is dropped, and what puts it back, `deletes` first,
/// waits there for it to read again. After it nothing of the writer's reaches the terminal.
pub(super) fn put_back(deletes: &str) {
    term_out::abandon();
    let until = Instant::now() + TRIED_FOR;
    make_room(until);
    let last = last_words(false, deletes);
    put(last.as_bytes(), until);
    modes_as_before();
}

/// Drop what the terminal hasn't read until the write in hand has ended, or
/// `until`.
fn make_room(until: Instant) {
    while !term_out::drained_within(TRY_EVERY) && Instant::now() < until {
        drop_output();
    }
}

/// What puts the terminal back, `deletes` first, for one that `caught_up` or one
/// that may be left inside a sequence.
fn last_words(caught_up: bool, deletes: &str) -> String {
    // CAN, then ST: a sequence cut short takes nothing of what follows. CAN ends
    // no image's data in Kitty and no passthrough in tmux.
    let mut last = String::from(if caught_up { "" } else { "\x18\x1b\\" });
    last.push_str(deletes);
    last.push_str(&super::terminal_restore_seq());
    last
}

/// Whether input waits in the terminal, unread.
fn input_waits() -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    super::crossterm_tty().is_ok_and(|tty| {
        let mut waits = [PollFd::new(&tty, PollFlags::IN)];
        poll(&mut waits, Some(&Timespec::default())).is_ok()
            && waits[0].revents().contains(PollFlags::IN)
    })
}

/// Drop what the terminal hasn't read, and wake a write that waits for room:
/// Linux wakes it only as the terminal's modes are set.
fn drop_output() {
    if let Ok(tty) = super::crossterm_tty() {
        let _ = tcflush(&tty, QueueSelector::OFlush);
    }
    modes_as_before();
}

/// Set the terminal's modes to what they were before spyc.
fn modes_as_before() {
    if let Some(termios) = ORIGINAL_TERMIOS.get() {
        // SAFETY: `termios` is what `tcgetattr` filled for this descriptor.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, termios) };
    }
}

/// Write `bytes` to the terminal through the descriptor that never waits,
/// dropping what it hasn't read to make room, until `until`.
fn put(mut bytes: &[u8], until: Instant) {
    let Some(out) = RESTORE_OUT.get() else {
        return;
    };
    while !bytes.is_empty() {
        match rustix::io::write(out, bytes).map_err(io::Error::from) {
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                drop_output();
                std::thread::sleep(TRY_EVERY);
            }
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CAN ends no image's data in Kitty and no passthrough in tmux, which take
    /// ST: without it, a cut one would swallow the first delete.
    #[test]
    fn an_images_data_cut_short_swallows_no_delete() {
        let deletes = "\x1b_Ga=d,d=I,i=7,q=2\x1b\\";
        let cut = last_words(false, deletes);
        assert!(cut.starts_with(&format!("\x18\x1b\\{deletes}")), "{cut:?}");
        let whole = last_words(true, deletes);
        assert!(whole.starts_with(deletes), "{whole:?}");
    }
}
