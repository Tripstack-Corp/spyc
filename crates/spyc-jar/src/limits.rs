//! The time limits a jar keeps that its clients rely on.
//!
//! A client that waits on a jar for less than the jar's longest silence takes
//! a busy jar for a gone one, and one heard from less often than the jar's
//! deadline loses its lease (`docs/architecture/jars/wire-v1.md` → "A jar's time
//! limits"). spyc checks its own waits against these when it compiles.

use std::time::Duration;

use crate::upgrade::{
    FIRST_START, FIRST_VALIDATION, FLUSH_DEADLINE, HOLDER_ANSWER, OUTPUT_GRACE, PARK_DEADLINE,
    PARKED_VALIDATION,
};

/// The longest a jar reads nothing from its clients and answers none of them.
///
/// Parked for an upgrade: from reaching the park through the flush and the
/// parked validation of the new binary, its output included (the sum adds
/// `OUTPUT_GRACE` again, a margin the jar doesn't take), to the holder's
/// answer. A client's frames queue meanwhile and are read after. The `exec`
/// itself is the system's, and no clock of the jar's bounds it, nor the new
/// image's read of the blob, which lasts while the holder's end of the pipe
/// is open (#1921).
pub const PARKED_AT_MOST: Duration = PARK_DEADLINE
    .saturating_add(FLUSH_DEADLINE)
    .saturating_add(PARKED_VALIDATION)
    .saturating_add(OUTPUT_GRACE)
    .saturating_add(HOLDER_ANSWER);

/// The sum of the deadlines a jar keeps before it answers an upgrade with
/// `upgraded` or `refused`; copying the binary, the `exec` and the resume have none.
///
/// The new binary's copy and first start, then the first validation and its
/// output, while the program is still served, then the parked path. A requester that waits less reports
/// a failed upgrade that then succeeds.
pub const UPGRADE_AT_MOST: Duration = FIRST_START
    .saturating_add(FIRST_VALIDATION)
    .saturating_add(OUTPUT_GRACE)
    .saturating_add(PARKED_AT_MOST);

/// The most input a jar holds for its program unread.
///
/// Past it the jar refuses more ("the program isn't reading its input"). A
/// client sends no more at once than fits, since nothing tells it what the
/// program has read.
pub const INBOX_CAP: usize = crate::proto::MAX_FRAME;

/// The least a client's computed wait may be: a socket takes a zero timeout
/// as none, which waits for ever.
pub const SHORTEST_WAIT: Duration = Duration::from_millis(1);

/// How long a jar goes without hearing from its owner before it ends the
/// owner's lease.
///
/// Unless its start says otherwise (`--deadline-ms`): an owner with nothing
/// to send pings more often.
pub const OWNER_DEADLINE: Duration = Duration::from_secs(10);

/// How long an ask to end holds.
///
/// A kill within it is the same end's, sent for a program that didn't end in time,
/// and not for what one that did has left. Past the longest a spyc tries one end
/// over, connection after connection.
pub const ASK_HOLDS: Duration = Duration::from_secs(90);

/// [`ASK_HOLDS`], or as many milliseconds as a debug build's
/// `SPYC_JAR_ASK_HOLDS_MS` says.
#[cfg(debug_assertions)]
pub(crate) fn ask_holds() -> Duration {
    (crate::knobs::var("SPYC_JAR_ASK_HOLDS_MS").ok())
        .and_then(|ms| ms.parse().ok())
        .map_or(ASK_HOLDS, Duration::from_millis)
}

#[cfg(not(debug_assertions))]
pub(crate) const fn ask_holds() -> Duration {
    ASK_HOLDS
}

/// How long a stretched deadline is: past any answer a test could wait for.
#[cfg(debug_assertions)]
const STRETCHED: Duration = Duration::from_secs(3600);

/// A deadline a debug build may be told to stretch.
#[derive(Clone, Copy)]
pub(crate) enum Stretch {
    /// How long a lookup may wait to ask its one question.
    Lookup,
    /// The first validation of a new binary, while the program is served.
    Validation,
    /// The second validation of a new binary, made with the jar parked.
    Parked,
}

/// `deadline`, or an hour when a debug build's `SPYC_JAR_STRETCH` names
/// `which` (`lookup`, `validation`, `parked`, comma-separated): with the
/// deadline far past any answer, a test can tell a jar that acts at once from
/// one that waits for the deadline, and a slow machine's check of a good binary
/// refuses no upgrade (#2042). A release build reads no environment for it.
#[cfg(debug_assertions)]
pub(crate) fn stretched(which: Stretch, deadline: Duration) -> Duration {
    let name = match which {
        Stretch::Lookup => "lookup",
        Stretch::Validation => "validation",
        Stretch::Parked => "parked",
    };
    let asked =
        crate::knobs::var("SPYC_JAR_STRETCH").is_ok_and(|v| v.split(',').any(|w| w == name));
    if asked { STRETCHED } else { deadline }
}

#[cfg(not(debug_assertions))]
pub(crate) const fn stretched(_: Stretch, deadline: Duration) -> Duration {
    deadline
}
