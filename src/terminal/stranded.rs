//! Keys left waiting in the terminal (#2574). crossterm 0.29 hears of input
//! once, as it comes. Told of a window's change at the same time, it returns
//! the change and forgets the input; and of a burst longer than its buffer it
//! reads only the first part. What is left waits, unread, until another key.
//! So once an event was read and nothing follows it, the input reader asks
//! the terminal itself, and has crossterm told again of what waits there.
//!
//! Setting the terminal's modes tells it, if only one changes: Linux wakes a
//! terminal's readers whatever is set, macOS (XNU's `ttioctl_locked`) for the
//! line mode, `VMIN` or `VTIME` alone.

use std::os::fd::AsFd;

/// Have crossterm told of the input that waits in the terminal, if any does.
/// Only while spyc has the terminal and has it raw: another's modes stay as
/// they are.
pub fn tell_again() {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let Ok(tty) = super::crossterm_tty() else {
        return;
    };
    let mut waits = [PollFd::new(&tty, PollFlags::IN)];
    let polled = poll(&mut waits, Some(&Timespec::default()));
    // A hangup reads as input too, and is the close watch's.
    if polled.is_err() || waits[0].revents() != PollFlags::IN || !super::owns_foreground() {
        return;
    }
    wake_readers(&tty);
}

/// Change `VTIME` of a raw `tty` and put it back. It times the bytes of one
/// read, and the input reader, the only one to read, is the one that calls.
fn wake_readers(tty: impl AsFd) {
    use rustix::termios::{LocalModes, OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr};
    let Ok(modes) = tcgetattr(&tty) else {
        return;
    };
    if modes.local_modes.contains(LocalModes::ICANON) {
        return;
    }
    let mut other = modes.clone();
    other.special_codes[SpecialCodeIndex::VTIME] ^= 1;
    for set in [&other, &modes] {
        let _ = tcsetattr(&tty, OptionalActions::Now, set);
    }
}

/// Drop the input that waits in the terminal, unread: before a program takes
/// the terminal, which would read it (#2617).
pub fn drop_unread() {
    use rustix::termios::{QueueSelector, tcflush};
    if super::owns_foreground()
        && let Ok(tty) = super::crossterm_tty()
    {
        let _ = tcflush(&tty, QueueSelector::IFlush);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::close_watch::tests::pty;
    use rustix::termios::{OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr};

    /// Told again of its input, a raw terminal has the modes it had.
    #[test]
    fn a_terminal_told_again_keeps_its_modes() {
        let (_master, tty) = pty();
        let mut raw = tcgetattr(&tty).unwrap();
        raw.make_raw();
        for tenths in [0, 1, 5] {
            raw.special_codes[SpecialCodeIndex::VTIME] = tenths;
            tcsetattr(&tty, OptionalActions::Now, &raw).unwrap();
            let before = format!("{:?}", tcgetattr(&tty).unwrap());
            wake_readers(&tty);
            assert_eq!(format!("{:?}", tcgetattr(&tty).unwrap()), before);
        }
    }
}
