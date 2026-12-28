//! How much was typed into a tab on another host that no answer of its jar's came
//! for as its link failed: input never sent, and input sent that nobody knows
//! the fate of (#2182). The tab is taken back with the first, which is sent
//! then, and says how much the second was, which never goes again.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::pane::jar::Signals;

/// Both kinds, in bytes.
#[derive(Default)]
pub(in crate::pane::jar) struct Undelivered(AtomicUsize);

/// "1 byte", "2 bytes".
pub fn bytes_of(n: usize) -> String {
    format!("{n} byte{}", if n == 1 { "" } else { "s" })
}

impl Undelivered {
    pub(super) fn add(&self, bytes: usize) {
        self.0.fetch_add(bytes, Ordering::AcqRel);
    }
}

impl Signals {
    /// How many bytes of input a jar on another host never answered for, its
    /// connection failed: none once the program itself ended.
    pub fn undelivered(&self) -> usize {
        if self.0.program_ended() {
            return 0;
        }
        self.0.undelivered.0.load(Ordering::Acquire)
    }
}
