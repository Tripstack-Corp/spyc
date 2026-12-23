//! When a take-back with no token for its jar asks the jar again (#2522). A
//! leaf, so `tests/jar_take_missing_token.rs` includes it by path and runs
//! this decision itself.

use std::time::Duration;

use spyc_jar::lock::LockState;

/// How long a take-back with no token for its jar waits on a held lock before
/// it gives up. A discard forgets the token a moment before the jar lets its
/// lock go, so the wait only spans that gap, even on a loaded machine; a live
/// owner whose token is really lost still fails within this.
pub const NO_TOKEN_WAIT: Duration = Duration::from_secs(5);

/// Whether a take-back with no token for its jar asks the jar again, given its
/// lock `lock` and how long it has been without a token. Only a held lock is
/// asked again, and only for `NO_TOKEN_WAIT`; a free or unreadable lock ends the
/// try at once.
#[must_use]
pub fn no_token_asks_again(lock: LockState, held_for: Duration) -> bool {
    lock == LockState::Held && held_for < NO_TOKEN_WAIT
}
