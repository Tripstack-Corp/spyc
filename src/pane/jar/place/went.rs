//! How many records went before the newest one set aside, as that one says it.

use std::path::Path;

use super::ASIDE_AT_MOST;

/// The line the newest record set aside carries when older ones went to keep
/// the bound, its count first.
pub(super) fn went_line(went: u64) -> String {
    format!(
        "spyc: {} deleted, to keep no more than {ASIDE_AT_MOST}.",
        crate::words::counted(went, "older record")
    )
}

/// How many records the one at `record` says went before it, in [`went_line`]'s
/// words or an older spyc's.
pub(super) fn went_before(record: &Path) -> u64 {
    std::fs::read_to_string(record)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains(" older record"))
        .find_map(|l| l.strip_prefix("spyc: ")?.split(' ').next()?.parse().ok())
        .unwrap_or(0)
}
