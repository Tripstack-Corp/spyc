//! The finished tasks, counted by how they ended, as the divider shows them.

use crate::pane::pty_host::Verdict;

/// How many finished tasks ended each way: succeeded, failed (a code, a
/// signal, or a wait that failed), or with no exit to judge by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DoneCounts {
    pub succeeded: usize,
    pub failed: usize,
    pub unknown: usize,
}

impl DoneCounts {
    pub const fn total(self) -> usize {
        self.succeeded + self.failed + self.unknown
    }

    /// Each count with its verdict's glyph, `M✓K✗J?`, a count of 0 left out.
    /// An end with no exit to judge by is counted under `?`, apart from both
    /// others, so its glyph and number say so without colour.
    pub fn tag(self) -> String {
        [
            (self.succeeded, Verdict::Succeeded),
            (self.failed, Verdict::Failed),
            (self.unknown, Verdict::Unknown),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .fold(String::new(), |mut tag, (n, verdict)| {
            use std::fmt::Write as _;
            let _ = write!(tag, "{n}{}", verdict.glyph());
            tag
        })
    }
}
