//! What was typed into a tab on another host as its link failed, and no answer
//! of its jar's came for: input never sent, and input sent that nobody knows
//! the fate of (#2182). A local jar's tab is taken back with the first and says
//! the second at once; a link that drops takes both, so the tab says how many
//! bytes, and `^d` and the like ask about them.

use std::sync::{Mutex, PoisonError};

use super::Link;
use crate::pane::jar::Signals;

#[derive(Default)]
pub(in crate::pane::jar) struct Undelivered(Mutex<Count>);

#[derive(Default)]
struct Count {
    bytes: usize,
    /// How many of them the tab has said.
    said: usize,
    /// The link has dropped, and nothing of them goes again.
    dropped: bool,
}

/// "1 byte", "2 bytes".
pub fn bytes_of(n: usize) -> String {
    format!("{n} byte{}", if n == 1 { "" } else { "s" })
}

impl Undelivered {
    fn lock(&self) -> std::sync::MutexGuard<'_, Count> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn add(&self, bytes: usize) {
        self.lock().bytes += bytes;
    }

    pub(super) fn drop_link(&self) {
        self.lock().dropped = true;
    }

    pub(super) fn link_dropped(&self) -> bool {
        self.lock().dropped
    }

    /// What the tab says once its link to `host` has dropped, each time more
    /// is counted.
    pub(in crate::pane::jar) fn take_note(&self, host: &str) -> Option<String> {
        let mut count = self.lock();
        if !count.dropped || count.bytes == count.said {
            return None;
        }
        count.said = count.bytes;
        let bytes = bytes_of(count.bytes);
        drop(count);
        Some(format!(
            "{bytes} of input may not have reached the program: the link to {host} dropped, and they \
             aren't sent again"
        ))
    }
}

impl Link {
    /// Whether the link to another host was found to have dropped.
    pub(super) fn dropped(&self) -> bool {
        self.undelivered.link_dropped()
    }
}

impl Signals {
    /// Whether the link to another host was found to have dropped.
    pub fn link_dropped(&self) -> bool {
        self.0.dropped()
    }

    /// How many bytes of input a jar on another host never answered for, its
    /// connection failed: none once the program itself ended.
    pub fn undelivered(&self) -> usize {
        if self.0.program_ended() {
            return 0;
        }
        self.0.undelivered.lock().bytes
    }
}

#[cfg(test)]
mod tests {
    use super::Undelivered;

    /// Said once the link is known to have dropped, whole, and again only
    /// once there is more.
    #[test]
    fn what_a_dropped_link_took_is_said_whole_and_once() {
        let count = Undelivered::default();
        count.add(4);
        assert_eq!(count.take_note("lap"), None, "a stall's is sent again");
        count.drop_link();
        count.add(5);
        let said = count.take_note("lap").unwrap_or_default();
        assert!(said.starts_with("9 bytes of input"), "{said}");
        assert_eq!(count.take_note("lap"), None);
        count.add(1);
        let said = count.take_note("lap").unwrap_or_default();
        assert!(said.starts_with("10 bytes"), "{said}");
    }
}
