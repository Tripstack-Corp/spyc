//! #2522: a take-back whose token a discard just forgot is asked again while
//! the jar's lock is still held, for a bounded wait; with its lock free, or
//! past that wait, it is not. The decision is `src/pane/jar/no_token.rs`,
//! included by path so this test runs the production code, and the take-back
//! loop in `src/pane/jar/take.rs` calls it.

#[path = "../src/pane/jar/no_token.rs"]
#[allow(dead_code)]
mod no_token;

use std::time::Duration;

use no_token::{NO_TOKEN_WAIT, no_token_asks_again};
use spyc_jar::lock::LockState;

#[test]
fn a_missing_token_waits_out_a_jar_still_holding_its_lock() {
    assert!(
        no_token_asks_again(LockState::Held, Duration::ZERO),
        "a held lock with no token is asked again"
    );
    assert!(
        !no_token_asks_again(LockState::Free, Duration::ZERO),
        "a free lock with no token is not asked again"
    );
    assert!(
        !no_token_asks_again(LockState::Unknown, Duration::ZERO),
        "an unreadable lock with no token is not asked again"
    );
    assert!(
        !no_token_asks_again(LockState::Held, NO_TOKEN_WAIT),
        "a held lock with no token is not asked again past the bounded wait"
    );
}
