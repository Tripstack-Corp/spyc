//! The last of what a program with no screen printed: a `!` capture's or a
//! background task's.

/// Soft cap on the output kept. When exceeded, drop bytes from the head (keep
/// the tail) -- the tail of a long build is what the user usually wants.
/// 1 MB ≈ ~10K lines of plain text.
pub const TASK_BUFFER_CAP: usize = 1_048_576;

/// The last bytes a program printed, and how many there were in all, so that a
/// reader of them can go on from where it was ([`Self::since`]).
#[derive(Default)]
pub struct OutputTail {
    bytes: Vec<u8>,
    total: u64,
    /// How often what was printed was changed, or begun again: a reader of what
    /// it was starts over.
    changes: u32,
}

/// How far a reader has read; by default, nothing yet.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReadTo {
    total: u64,
    changes: u32,
}

impl OutputTail {
    /// Add `bytes`. [`Self::trim`] once each reader has them.
    pub fn extend_from_slice(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
        self.total += bytes.len() as u64;
    }

    /// The oldest bytes, which [`Self::trim`] drops.
    pub fn past_cap(&self) -> &[u8] {
        &self.bytes[..self.bytes.len().saturating_sub(TASK_BUFFER_CAP)]
    }

    /// Drop the oldest bytes past [`TASK_BUFFER_CAP`]. It moves the rest, so
    /// it is for once a drain and not each piece.
    pub fn trim(&mut self) {
        let past = self.past_cap().len();
        self.bytes.drain(..past);
    }

    /// Forget it all: the program's output is about to be given again.
    pub fn clear(&mut self) {
        self.change(Vec::clear);
    }

    /// Change what was printed.
    pub fn change<T>(&mut self, change: impl FnOnce(&mut Vec<u8>) -> T) -> T {
        self.changes += 1;
        change(&mut self.bytes)
    }

    /// Where a reader of all there is has got to.
    pub const fn end(&self) -> ReadTo {
        ReadTo {
            total: self.total,
            changes: self.changes,
        }
    }

    /// What came after `read`; `None` when some of that is gone, or what was
    /// read has changed.
    pub fn since(&self, read: ReadTo) -> Option<&[u8]> {
        let new = usize::try_from(self.total.checked_sub(read.total)?).ok()?;
        let from = self.bytes.len().checked_sub(new)?;
        (read.changes == self.changes).then(|| &self.bytes[from..])
    }
}

impl std::ops::Deref for OutputTail {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl From<Vec<u8>> for OutputTail {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            total: bytes.len() as u64,
            bytes,
            changes: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OutputTail, TASK_BUFFER_CAP};

    #[test]
    fn leaves_small_buffer_untouched() {
        let mut buf = OutputTail::from(vec![b'x'; 100]);
        buf.trim();
        assert_eq!(buf.len(), 100);
    }

    #[test]
    fn front_trims_oversized_buffer_to_cap_keeping_the_tail() {
        // Oldest bytes (b'A') are dropped; the most-recent CAP bytes survive.
        let mut buf = OutputTail::from(vec![b'A'; TASK_BUFFER_CAP]);
        buf.extend_from_slice(&[b'B'; 4096]);
        buf.trim();
        assert_eq!(buf.len(), TASK_BUFFER_CAP);
        // The retained window is the tail: all the new B's plus the most
        // recent A's, with the oldest 4096 A's dropped from the front.
        assert_eq!(buf[buf.len() - 4096..], [b'B'; 4096]);
        assert_eq!(buf[0], b'A');
    }

    #[test]
    fn exactly_cap_is_not_trimmed() {
        let mut buf = OutputTail::from(vec![b'z'; TASK_BUFFER_CAP]);
        buf.trim();
        assert_eq!(buf.len(), TASK_BUFFER_CAP);
    }

    /// A reader gets what is new to it, or is told to start over.
    #[test]
    fn a_reader_goes_on_from_where_it_was_or_starts_over() {
        let mut buf = OutputTail::from(b"one".to_vec());
        let read = buf.end();
        assert_eq!(buf.since(read), Some(&b""[..]));
        buf.extend_from_slice(b"two");
        assert_eq!(buf.since(read), Some(&b"two"[..]));
        let read = buf.end();
        buf.change(|bytes| bytes.truncate(1));
        assert_eq!(buf.since(read), None, "it changed");
        let read = buf.end();
        buf.extend_from_slice(&vec![b'x'; TASK_BUFFER_CAP]);
        buf.extend_from_slice(b"y");
        assert!(buf.since(read).is_some(), "not trimmed yet");
        buf.trim();
        assert_eq!(buf.since(read), None, "its start is gone");
        let read = buf.end();
        buf.clear();
        buf.extend_from_slice(b"z");
        assert_eq!(buf.since(read), None, "it began again");
    }
}
