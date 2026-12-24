//! A reader that never waits in a read. On macOS a read that waits as its
//! peer shuts or closes the connection can miss that end and wait for good
//! (#1998, #2582), where a `poll` begun afterwards says it. So each read here
//! follows a poll that found something to read, and the poll is begun again
//! every [`LOOK`].

use std::io::Read;
use std::os::fd::AsFd;
use std::time::Duration;

/// How long one poll waits: an end one missed is seen by the next.
const LOOK: Duration = Duration::from_secs(1);

/// Reads of the descriptor it holds, each made once there is something to
/// read: bytes, an end or an error.
pub struct Awaited<F>(pub F);

impl<F: AsFd> Read for Awaited<F> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while !crate::jar::ready(&self.0, rustix::event::PollFlags::IN, LOOK) {}
        Ok(rustix::io::read(&self.0, buf)?)
    }
}
