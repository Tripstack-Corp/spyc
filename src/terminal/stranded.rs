//! Keys left waiting in the terminal (#2574). crossterm 0.29 hears of input
//! once, as it comes. Told of a window's change at the same time, it returns
//! the change and forgets the input; and of a burst longer than its buffer it
//! reads only the first part. What is left waits, unread, until another key.
//! So once an event was read and nothing follows it, the input reader asks
//! the terminal itself, and has crossterm told again of what waits there.
//!
//! That is for Linux only: setting the terminal's modes, to what they are, wakes whoever
//! waits to read it. macOS wakes them only when the line mode changes.

/// Have crossterm told of the input that waits in the terminal, if any does.
/// Only while spyc has the terminal and has it raw: another's modes stay as
/// they are.
#[cfg(target_os = "linux")]
pub fn tell_again() {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
    let Ok(tty) = super::crossterm_tty() else {
        return;
    };
    let mut waits = [PollFd::new(&tty, PollFlags::IN)];
    let polled = poll(&mut waits, Some(&Timespec::default()));
    // A hangup reads as input too, and is the close watch's.
    if polled.is_err() || waits[0].revents() != PollFlags::IN || !super::owns_foreground() {
        return;
    }
    if let Ok(modes) = tcgetattr(&tty)
        && !modes.local_modes.contains(LocalModes::ICANON)
    {
        let _ = tcsetattr(&tty, OptionalActions::Now, &modes);
    }
}

#[cfg(not(target_os = "linux"))]
pub const fn tell_again() {}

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
